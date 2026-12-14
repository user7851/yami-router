use crate::PayloadDigest;
use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransferLimits {
    pub max_transfer_bytes: u64,
    pub max_chunk_bytes: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransferOpenMetadata {
    pub declared_length: u64,
    pub declared_digest: Option<PayloadDigest>,
    pub media_type: String,
    pub chunk_limit: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompleteTransfer {
    length: u64,
    digest: Option<PayloadDigest>,
    media_type: String,
}

impl CompleteTransfer {
    pub fn length(&self) -> u64 {
        self.length
    }

    pub fn digest(&self) -> Option<&PayloadDigest> {
        self.digest.as_ref()
    }

    pub fn media_type(&self) -> &str {
        &self.media_type
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferPhase {
    AwaitingOpen,
    Open,
    Complete,
    Aborted,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TransferError {
    AlreadyOpened,
    NotOpen,
    Terminal,
    SequenceNotIncreasing,
    DeclaredLengthExceedsLimit,
    ChunkLimitInvalid,
    ChunkExceedsLimit,
    DeclaredLengthExceeded,
    LengthOverflow,
    FinishLengthMismatch,
    DigestMismatch,
}

impl fmt::Display for TransferError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::AlreadyOpened => "transfer has already been opened",
            Self::NotOpen => "transfer is not open",
            Self::Terminal => "transfer is already terminal",
            Self::SequenceNotIncreasing => "transfer sequence must increase strictly",
            Self::DeclaredLengthExceedsLimit => "declared transfer length exceeds configured limit",
            Self::ChunkLimitInvalid => {
                "open chunk limit must be nonzero and within configured limit"
            }
            Self::ChunkExceedsLimit => "chunk length exceeds configured limit",
            Self::DeclaredLengthExceeded => "chunk would exceed declared transfer length",
            Self::LengthOverflow => "transfer byte count overflow",
            Self::FinishLengthMismatch => {
                "finish length does not match accepted chunks and declaration"
            }
            Self::DigestMismatch => "finish digest does not match declared digest",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for TransferError {}

#[derive(Clone, Debug)]
enum State {
    AwaitingOpen,
    Open {
        metadata: TransferOpenMetadata,
        received_bytes: u64,
        last_sequence: u64,
    },
    Complete(CompleteTransfer),
    Aborted,
}

#[derive(Clone, Debug)]
pub struct TransferLifecycle {
    limits: TransferLimits,
    state: State,
}

impl TransferLifecycle {
    pub fn new(limits: TransferLimits) -> Self {
        Self {
            limits,
            state: State::AwaitingOpen,
        }
    }

    pub fn phase(&self) -> TransferPhase {
        match &self.state {
            State::AwaitingOpen => TransferPhase::AwaitingOpen,
            State::Open { .. } => TransferPhase::Open,
            State::Complete(_) => TransferPhase::Complete,
            State::Aborted => TransferPhase::Aborted,
        }
    }

    pub fn open(
        &mut self,
        sequence: u64,
        metadata: TransferOpenMetadata,
    ) -> Result<(), TransferError> {
        if !matches!(&self.state, State::AwaitingOpen) {
            return Err(if matches!(self.state, State::Open { .. }) {
                TransferError::AlreadyOpened
            } else {
                TransferError::Terminal
            });
        }
        if metadata.declared_length > self.limits.max_transfer_bytes {
            return Err(TransferError::DeclaredLengthExceedsLimit);
        }
        if metadata.chunk_limit == 0 || metadata.chunk_limit > self.limits.max_chunk_bytes {
            return Err(TransferError::ChunkLimitInvalid);
        }
        self.state = State::Open {
            metadata,
            received_bytes: 0,
            last_sequence: sequence,
        };
        Ok(())
    }

    pub fn accept_chunk(&mut self, sequence: u64, chunk_length: u64) -> Result<(), TransferError> {
        let State::Open {
            metadata,
            received_bytes,
            last_sequence,
        } = &mut self.state
        else {
            return Err(if matches!(&self.state, State::AwaitingOpen) {
                TransferError::NotOpen
            } else {
                TransferError::Terminal
            });
        };
        if sequence <= *last_sequence {
            return Err(TransferError::SequenceNotIncreasing);
        }
        if chunk_length > self.limits.max_chunk_bytes as u64
            || chunk_length > metadata.chunk_limit as u64
        {
            return Err(TransferError::ChunkExceedsLimit);
        }
        let next = received_bytes
            .checked_add(chunk_length)
            .ok_or(TransferError::LengthOverflow)?;
        if next > self.limits.max_transfer_bytes || next > metadata.declared_length {
            return Err(TransferError::DeclaredLengthExceeded);
        }
        *received_bytes = next;
        *last_sequence = sequence;
        Ok(())
    }

    pub fn finish(
        &mut self,
        sequence: u64,
        actual_length: u64,
        actual_digest: Option<PayloadDigest>,
    ) -> Result<&CompleteTransfer, TransferError> {
        let State::Open {
            metadata,
            received_bytes,
            last_sequence,
        } = &self.state
        else {
            return Err(if matches!(&self.state, State::AwaitingOpen) {
                TransferError::NotOpen
            } else {
                TransferError::Terminal
            });
        };
        if sequence <= *last_sequence {
            return Err(TransferError::SequenceNotIncreasing);
        }
        if actual_length != *received_bytes || actual_length != metadata.declared_length {
            return Err(TransferError::FinishLengthMismatch);
        }
        if let Some(declared) = &metadata.declared_digest {
            if actual_digest.as_ref() != Some(declared) {
                return Err(TransferError::DigestMismatch);
            }
        }
        let completed = CompleteTransfer {
            length: actual_length,
            digest: actual_digest,
            media_type: metadata.media_type.clone(),
        };
        self.state = State::Complete(completed);
        let State::Complete(completed) = &self.state else {
            unreachable!()
        };
        Ok(completed)
    }

    pub fn abort(&mut self, sequence: u64) -> Result<(), TransferError> {
        let State::Open { last_sequence, .. } = &self.state else {
            return Err(if matches!(&self.state, State::AwaitingOpen) {
                TransferError::NotOpen
            } else {
                TransferError::Terminal
            });
        };
        if sequence <= *last_sequence {
            return Err(TransferError::SequenceNotIncreasing);
        }
        self.state = State::Aborted;
        Ok(())
    }

    pub fn complete(&self) -> Option<&CompleteTransfer> {
        match &self.state {
            State::Complete(complete) => Some(complete),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lifecycle() -> TransferLifecycle {
        TransferLifecycle::new(TransferLimits {
            max_transfer_bytes: 10,
            max_chunk_bytes: 4,
        })
    }

    fn open(length: u64) -> TransferOpenMetadata {
        TransferOpenMetadata {
            declared_length: length,
            declared_digest: None,
            media_type: "application/octet-stream".into(),
            chunk_limit: 4,
        }
    }

    #[test]
    fn happy_path_publishes_only_after_matching_finish() {
        let mut transfer = lifecycle();
        transfer.open(10, open(6)).unwrap();
        transfer.accept_chunk(11, 4).unwrap();
        transfer.accept_chunk(12, 2).unwrap();
        assert!(transfer.complete().is_none());
        let complete = transfer.finish(13, 6, None).unwrap();
        assert_eq!(complete.length(), 6);
        assert_eq!(complete.media_type(), "application/octet-stream");
        assert_eq!(transfer.phase(), TransferPhase::Complete);
    }

    #[test]
    fn duplicate_or_out_of_order_sequence_is_rejected_without_advancing() {
        let mut transfer = lifecycle();
        transfer.open(5, open(4)).unwrap();
        assert_eq!(
            transfer.accept_chunk(5, 1),
            Err(TransferError::SequenceNotIncreasing)
        );
        transfer.accept_chunk(7, 2).unwrap();
        assert_eq!(
            transfer.accept_chunk(6, 1),
            Err(TransferError::SequenceNotIncreasing)
        );
        transfer.accept_chunk(8, 2).unwrap();
        transfer.finish(9, 4, None).unwrap();
    }

    #[test]
    fn declared_and_configured_limits_are_enforced_before_chunk_acceptance() {
        let mut too_large = lifecycle();
        assert_eq!(
            too_large.open(1, open(11)),
            Err(TransferError::DeclaredLengthExceedsLimit)
        );
        assert_eq!(too_large.phase(), TransferPhase::AwaitingOpen);

        let mut transfer = lifecycle();
        transfer.open(1, open(5)).unwrap();
        assert_eq!(
            transfer.accept_chunk(2, 5),
            Err(TransferError::ChunkExceedsLimit)
        );
        transfer.accept_chunk(2, 4).unwrap();
        assert_eq!(
            transfer.accept_chunk(3, 2),
            Err(TransferError::DeclaredLengthExceeded)
        );
        transfer.accept_chunk(3, 1).unwrap();
        transfer.finish(4, 5, None).unwrap();
    }

    #[test]
    fn finish_checks_length_and_declared_digest() {
        let digest = PayloadDigest {
            algorithm: "sha-256".into(),
            value: vec![1, 2, 3],
        };
        let mut transfer = lifecycle();
        let mut metadata = open(2);
        metadata.declared_digest = Some(digest.clone());
        transfer.open(1, metadata).unwrap();
        transfer.accept_chunk(2, 2).unwrap();
        assert_eq!(
            transfer.finish(3, 1, Some(digest.clone())),
            Err(TransferError::FinishLengthMismatch)
        );
        assert_eq!(
            transfer.finish(3, 2, None),
            Err(TransferError::DigestMismatch)
        );
        transfer.finish(3, 2, Some(digest)).unwrap();
    }

    #[test]
    fn abort_and_finish_are_terminal_and_incomplete_never_completes() {
        let mut aborted = lifecycle();
        aborted.open(1, open(4)).unwrap();
        aborted.accept_chunk(2, 1).unwrap();
        aborted.abort(3).unwrap();
        assert!(aborted.complete().is_none());
        assert_eq!(aborted.accept_chunk(4, 1), Err(TransferError::Terminal));
        assert_eq!(aborted.finish(4, 1, None), Err(TransferError::Terminal));

        let mut completed = lifecycle();
        completed.open(1, open(0)).unwrap();
        completed.finish(2, 0, None).unwrap();
        assert_eq!(completed.abort(3), Err(TransferError::Terminal));
    }

    #[test]
    fn invalid_order_and_chunk_limit_are_rejected() {
        let mut transfer = lifecycle();
        assert_eq!(transfer.accept_chunk(1, 0), Err(TransferError::NotOpen));
        assert_eq!(
            transfer.open(
                1,
                TransferOpenMetadata {
                    chunk_limit: 0,
                    ..open(0)
                }
            ),
            Err(TransferError::ChunkLimitInvalid)
        );
        transfer.open(1, open(0)).unwrap();
        assert_eq!(
            transfer.finish(2, 1, None),
            Err(TransferError::FinishLengthMismatch)
        );
        assert_eq!(transfer.phase(), TransferPhase::Open);
    }
}
