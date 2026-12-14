#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProtocolVersion {
    pub major: u32,
    pub minor: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProtocolVersionRange {
    pub major: u32,
    pub min_minor: u32,
    pub max_minor: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VersionNegotiationError {
    InvalidRange,
    NoCommonVersion,
}

impl std::fmt::Display for VersionNegotiationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidRange => {
                formatter.write_str("protocol version range has min_minor > max_minor")
            }
            Self::NoCommonVersion => {
                formatter.write_str("protocol version ranges have no common version")
            }
        }
    }
}

impl std::error::Error for VersionNegotiationError {}

impl ProtocolVersionRange {
    pub fn validate(self) -> Result<(), VersionNegotiationError> {
        if self.min_minor > self.max_minor {
            return Err(VersionNegotiationError::InvalidRange);
        }
        Ok(())
    }

    pub fn highest_common(self, other: Self) -> Result<ProtocolVersion, VersionNegotiationError> {
        self.validate()?;
        other.validate()?;

        if self.major != other.major {
            return Err(VersionNegotiationError::NoCommonVersion);
        }

        let min_minor = self.min_minor.max(other.min_minor);
        let max_minor = self.max_minor.min(other.max_minor);
        if min_minor > max_minor {
            return Err(VersionNegotiationError::NoCommonVersion);
        }

        Ok(ProtocolVersion {
            major: self.major,
            minor: max_minor,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{ProtocolVersion, ProtocolVersionRange, VersionNegotiationError};

    #[test]
    fn selects_highest_minor_in_common_major_and_interval() {
        let local = ProtocolVersionRange {
            major: 1,
            min_minor: 1,
            max_minor: 5,
        };
        let remote = ProtocolVersionRange {
            major: 1,
            min_minor: 3,
            max_minor: 7,
        };

        assert_eq!(
            local.highest_common(remote),
            Ok(ProtocolVersion { major: 1, minor: 5 })
        );
    }

    #[test]
    fn rejects_different_majors_and_disjoint_minor_ranges() {
        let base = ProtocolVersionRange {
            major: 1,
            min_minor: 0,
            max_minor: 3,
        };
        assert_eq!(
            base.highest_common(ProtocolVersionRange {
                major: 2,
                min_minor: 0,
                max_minor: 3,
            }),
            Err(VersionNegotiationError::NoCommonVersion)
        );
        assert_eq!(
            base.highest_common(ProtocolVersionRange {
                major: 1,
                min_minor: 4,
                max_minor: 6,
            }),
            Err(VersionNegotiationError::NoCommonVersion)
        );
    }

    #[test]
    fn rejects_malformed_ranges_before_negotiation() {
        let invalid = ProtocolVersionRange {
            major: 1,
            min_minor: 4,
            max_minor: 2,
        };
        assert_eq!(
            invalid.validate(),
            Err(VersionNegotiationError::InvalidRange)
        );
        assert_eq!(
            invalid.highest_common(ProtocolVersionRange {
                major: 1,
                min_minor: 0,
                max_minor: 9,
            }),
            Err(VersionNegotiationError::InvalidRange)
        );
    }
}
