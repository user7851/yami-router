//! Byte staging for one multipart write. The owner handles request IDs, timeouts and commit.

#[derive(Debug, PartialEq, Eq)]
pub(super) enum UploadError {
    InvalidMultipart,
    ResourceExhausted,
    Inactive,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum PartStatus {
    Pending,
    Complete,
}

pub(super) struct UploadStaging {
    expected: u64,
    staging: Option<Staging>,
}

struct Staging {
    bytes: Vec<u8>,
    // None marks a complete document that is still subject to cancellation or an extra part.
    next_index: Option<u64>,
}

impl UploadStaging {
    pub(super) fn new(expected: u64) -> Result<Self, UploadError> {
        if expected == 0 {
            return Err(UploadError::InvalidMultipart);
        }
        Ok(Self {
            expected,
            staging: Some(Staging {
                bytes: Vec::new(),
                next_index: Some(0),
            }),
        })
    }

    /// Any rejected part discards staging, including a part received after `Complete`.
    pub(super) fn push(
        &mut self,
        index: u64,
        data: &[u8],
        last: bool,
    ) -> Result<PartStatus, UploadError> {
        let mut staging = self.staging.take().ok_or(UploadError::Inactive)?;
        if staging.next_index != Some(index) {
            return Err(UploadError::InvalidMultipart);
        }

        validate_part_length(
            staging.bytes.len() as u64,
            data.len() as u64,
            self.expected,
            last,
        )?;
        let status = if last {
            staging.next_index = None;
            PartStatus::Complete
        } else {
            // Every part adds at least one byte and a non-final part leaves bytes to receive.
            staging.next_index = Some(index + 1);
            PartStatus::Pending
        };
        let required = staging
            .bytes
            .len()
            .checked_add(data.len())
            .ok_or(UploadError::ResourceExhausted)?;
        if required > staging.bytes.capacity() {
            // Grow geometrically as parts arrive, but never reserve beyond the
            // declared document length simply to round up the last allocation.
            let declared = usize::try_from(self.expected).unwrap_or(usize::MAX);
            let capacity = staging.bytes.capacity().saturating_mul(2).max(8);
            let target = capacity.max(required).min(declared);
            staging
                .bytes
                .try_reserve_exact(target - staging.bytes.len())
                .map_err(|_| UploadError::ResourceExhausted)?;
        }
        staging.bytes.extend_from_slice(data);
        self.staging = Some(staging);
        Ok(status)
    }

    /// Only a complete document is visible. The owner can use it to prepare a write;
    /// it must still arbitrate commit against cancellation and extra parts.
    pub(super) fn document(&self) -> Option<&[u8]> {
        let staging = self.staging.as_ref()?;
        staging
            .next_index
            .is_none()
            .then_some(staging.bytes.as_slice())
    }

    pub(super) fn take_document(&mut self) -> Option<Vec<u8>> {
        self.document()?;
        self.staging.take().map(|staging| staging.bytes)
    }

    /// Release incomplete or complete staging. Disconnect can simply drop the upload.
    #[cfg(test)]
    pub(super) fn cancel(&mut self) {
        self.staging = None;
    }
}

fn validate_part_length(
    received: u64,
    size: u64,
    expected: u64,
    last: bool,
) -> Result<(), UploadError> {
    let end = received
        .checked_add(size)
        .ok_or(UploadError::InvalidMultipart)?;
    if size == 0 || end > expected || last != (end == expected) {
        return Err(UploadError::InvalidMultipart);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_is_invalid_and_maximum_length_does_not_preallocate() {
        assert!(matches!(
            UploadStaging::new(0),
            Err(UploadError::InvalidMultipart)
        ));
        let mut upload = UploadStaging::new(u64::MAX).unwrap();
        assert_eq!(upload.staging.as_ref().unwrap().bytes.capacity(), 0);
        assert_eq!(upload.push(0, b"x", false), Ok(PartStatus::Pending));
        assert_eq!(upload.document(), None);
        upload.cancel();
        assert!(upload.staging.is_none());
    }

    #[test]
    fn one_byte_can_be_the_whole_document() {
        let mut upload = UploadStaging::new(1).unwrap();
        assert_eq!(upload.document(), None);
        assert_eq!(upload.push(0, b"0", true), Ok(PartStatus::Complete));
        assert_eq!(upload.document(), Some(&b"0"[..]));
        assert_eq!(upload.staging.as_ref().unwrap().bytes.capacity(), 1);
    }

    #[test]
    fn geometric_growth_stops_at_the_declared_length() {
        const PART: usize = 1024;
        let mut upload = UploadStaging::new((32 * PART + 1) as u64).unwrap();
        for index in 0..32 {
            assert_eq!(
                upload.push(index, &[b'x'; PART], false),
                Ok(PartStatus::Pending)
            );
        }
        assert_eq!(upload.staging.as_ref().unwrap().bytes.capacity(), 32 * PART);
        assert_eq!(upload.push(32, b"!", true), Ok(PartStatus::Complete));
        let document = upload.take_document().unwrap();
        assert_eq!(document.capacity(), 32 * PART + 1);
        assert_eq!(document.len(), document.capacity());
        assert!(document[..32 * PART].iter().all(|&byte| byte == b'x'));
        assert_eq!(document.last(), Some(&b'!'));
        assert_eq!(upload.push(33, b"?", true), Err(UploadError::Inactive));
    }

    #[test]
    fn bad_parts_discard_the_upload_and_never_expose_bytes() {
        let cases: &[(&str, u64, &[u8], bool)] = &[
            ("repeated index", 0, b"b", false),
            ("skipped index", 2, b"b", false),
            ("empty non-final part", 1, b"", false),
            ("empty final part", 1, b"", true),
            ("premature last", 1, b"b", true),
            ("exact length without last", 1, b"bc", false),
            ("overrun without last", 1, b"bcd", false),
            ("overrun with last", 1, b"bcd", true),
        ];
        for &(label, index, data, last) in cases {
            let mut upload = UploadStaging::new(3).unwrap();
            assert_eq!(upload.push(0, b"a", false), Ok(PartStatus::Pending));
            assert_eq!(upload.document(), None, "{label}");
            assert_eq!(
                upload.push(index, data, last),
                Err(UploadError::InvalidMultipart),
                "{label}"
            );
            assert_eq!(upload.document(), None, "{label}");
            assert!(upload.staging.is_none(), "{label}");
            assert_eq!(
                upload.push(1, b"bc", true),
                Err(UploadError::Inactive),
                "{label}"
            );
        }
    }

    #[test]
    fn first_index_must_be_zero() {
        let mut upload = UploadStaging::new(1).unwrap();
        assert_eq!(
            upload.push(1, b"x", true),
            Err(UploadError::InvalidMultipart)
        );
        assert_eq!(upload.document(), None);
    }

    #[test]
    fn checked_length_handles_the_u64_boundary() {
        assert_eq!(
            validate_part_length(u64::MAX - 2, 1, u64::MAX, false),
            Ok(())
        );
        assert_eq!(
            validate_part_length(u64::MAX - 1, 1, u64::MAX, true),
            Ok(())
        );
        assert_eq!(
            validate_part_length(u64::MAX - 1, 2, u64::MAX, true),
            Err(UploadError::InvalidMultipart),
        );
    }

    #[test]
    fn extra_part_after_last_discards_the_complete_document() {
        let mut upload = UploadStaging::new(2).unwrap();
        assert_eq!(upload.push(0, b"ab", true), Ok(PartStatus::Complete));
        assert_eq!(upload.document(), Some(&b"ab"[..]));
        assert_eq!(
            upload.push(1, b"c", true),
            Err(UploadError::InvalidMultipart)
        );
        assert_eq!(upload.document(), None);
        assert!(upload.staging.is_none());
        assert_eq!(upload.push(1, b"c", true), Err(UploadError::Inactive));
    }

    #[test]
    fn independent_uploads_can_complete_cancel_or_disconnect() {
        let mut cancelled = UploadStaging::new(2).unwrap();
        let mut disconnected = UploadStaging::new(2).unwrap();
        let mut completed = UploadStaging::new(2).unwrap();
        assert_eq!(cancelled.push(0, b"a", false), Ok(PartStatus::Pending));
        assert_eq!(disconnected.push(0, b"b", false), Ok(PartStatus::Pending));
        assert_eq!(completed.push(0, b"[", false), Ok(PartStatus::Pending));

        cancelled.cancel();
        cancelled.cancel();
        assert!(cancelled.staging.is_none());
        assert_eq!(cancelled.push(1, b"a", true), Err(UploadError::Inactive));
        drop(disconnected);

        assert_eq!(completed.push(1, b"]", true), Ok(PartStatus::Complete));
        assert_eq!(completed.document(), Some(&b"[]"[..]));
        completed.cancel();
        assert!(completed.staging.is_none());
        assert_eq!(completed.document(), None);
        assert_eq!(completed.push(2, b"]", true), Err(UploadError::Inactive));
    }

    #[test]
    fn large_document_is_reassembled_byte_for_byte_across_split_utf8() {
        let mut document = br#"{"edits":[{"address":{"sample":true},"value":""#.to_vec();
        document.extend("я".repeat(4 * 1024 * 1024).as_bytes());
        document.extend_from_slice(b"\"}]}");
        let split = document.iter().position(|byte| !byte.is_ascii()).unwrap() + 1;
        let (first, rest) = document.split_at(split);
        assert!(std::str::from_utf8(first).is_err());
        assert!(std::str::from_utf8(rest).is_err());
        assert!(document.len() > 8 * 1024 * 1024);

        let mut upload = UploadStaging::new(document.len() as u64).unwrap();
        assert_eq!(upload.push(0, first, false), Ok(PartStatus::Pending));
        let parts = rest.chunks(256 * 1024);
        let part_count = parts.len();
        for (index, part) in parts.enumerate() {
            assert_eq!(upload.document(), None);
            let last = index + 1 == part_count;
            let status = if last {
                PartStatus::Complete
            } else {
                PartStatus::Pending
            };
            assert_eq!(upload.push(index as u64 + 1, part, last), Ok(status));
        }
        assert_eq!(upload.document(), Some(document.as_slice()));
        assert!(std::str::from_utf8(upload.document().unwrap()).is_ok());
    }
}
