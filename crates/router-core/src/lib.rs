use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(transparent)]
pub struct OpaqueId(String);

impl<'de> Deserialize<'de> for OpaqueId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

impl OpaqueId {
    pub fn new(value: impl Into<String>) -> Result<Self, IdError> {
        let value = value.into();
        if value.is_empty() {
            return Err(IdError::Empty);
        }
        if value.trim() != value {
            return Err(IdError::SurroundingWhitespace);
        }
        if value.len() > 128 {
            return Err(IdError::TooLong);
        }
        if value.chars().any(char::is_control) {
            return Err(IdError::ControlCharacter);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for OpaqueId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IdError {
    Empty,
    SurroundingWhitespace,
    TooLong,
    ControlCharacter,
}

impl fmt::Display for IdError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::Empty => "identifier must not be empty",
            Self::SurroundingWhitespace => "identifier must not have surrounding whitespace",
            Self::TooLong => "identifier must be at most 128 UTF-8 bytes",
            Self::ControlCharacter => "identifier must not contain control characters",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for IdError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeKind {
    Succeeded,
    Failed,
    Cancelled,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CauseCategory {
    InvalidInput,
    Unsupported,
    PermissionDenied,
    RouteNotFound,
    AmbiguousRoute,
    ConfigurationError,
    Unavailable,
    ResourceExhausted,
    Deadline,
    Cancelled,
    ModuleError,
    ProviderError,
    ProtocolError,
    TransportLost,
    RouterShutdown,
    RouterFailure,
    InternalError,
    ResultExpired,
    EventGap,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionKnowledge {
    NotStarted,
    PossiblyStarted,
    Completed,
    NotApplicable,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TerminalOutcome {
    pub outcome: OutcomeKind,
    pub cause: Option<CauseCategory>,
    pub execution: ExecutionKnowledge,
    pub safe_message: Option<String>,
    pub diagnostic_id: Option<OpaqueId>,
    pub retry_hint: bool,
    pub target_code_namespace: Option<String>,
    pub target_code: Option<String>,
}

impl TerminalOutcome {
    pub fn validate(&self) -> Result<(), TerminalOutcomeError> {
        match (self.outcome, self.cause, self.execution) {
            (OutcomeKind::Succeeded, None, ExecutionKnowledge::Completed) => Ok(()),
            (OutcomeKind::Succeeded, _, _) => Err(TerminalOutcomeError::InvalidSuccess),
            (OutcomeKind::Unknown, Some(_), ExecutionKnowledge::PossiblyStarted) => Ok(()),
            (OutcomeKind::Unknown, _, _) => Err(TerminalOutcomeError::InvalidUnknown),
            (_, Some(_), _) => Ok(()),
            (_, None, _) => Err(TerminalOutcomeError::MissingCause),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalOutcomeError {
    InvalidSuccess,
    InvalidUnknown,
    MissingCause,
}

impl fmt::Display for TerminalOutcomeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::InvalidSuccess => "succeeded outcome requires no cause and completed execution",
            Self::InvalidUnknown => {
                "unknown outcome requires a cause and possibly_started execution"
            }
            Self::MissingCause => "non-success outcome requires a cause",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for TerminalOutcomeError {}

#[cfg(test)]
mod tests {
    use super::{
        CauseCategory, ExecutionKnowledge, IdError, OpaqueId, OutcomeKind, TerminalOutcome,
    };

    #[test]
    fn terminal_outcome_round_trips_snake_case_semantics() {
        let outcome = TerminalOutcome {
            outcome: OutcomeKind::Unknown,
            cause: Some(CauseCategory::TransportLost),
            execution: ExecutionKnowledge::PossiblyStarted,
            safe_message: Some("connection lost".to_owned()),
            diagnostic_id: Some(OpaqueId::new("diag-1").unwrap()),
            retry_hint: false,
            target_code_namespace: None,
            target_code: None,
        };
        let json = serde_json::to_value(&outcome).unwrap();
        assert_eq!(json["outcome"], "unknown");
        assert_eq!(json["cause"], "transport_lost");
        assert_eq!(json["execution"], "possibly_started");
        assert_eq!(
            serde_json::from_value::<TerminalOutcome>(json).unwrap(),
            outcome
        );
        assert_eq!(outcome.validate(), Ok(()));
    }

    #[test]
    fn terminal_outcome_rejects_inconsistent_semantics() {
        let outcome = TerminalOutcome {
            outcome: OutcomeKind::Succeeded,
            cause: Some(CauseCategory::TransportLost),
            execution: ExecutionKnowledge::PossiblyStarted,
            safe_message: None,
            diagnostic_id: None,
            retry_hint: true,
            target_code_namespace: None,
            target_code: None,
        };
        assert!(outcome.validate().is_err());

        let outcome = TerminalOutcome {
            outcome: OutcomeKind::Failed,
            cause: None,
            execution: ExecutionKnowledge::NotStarted,
            safe_message: None,
            diagnostic_id: None,
            retry_hint: false,
            target_code_namespace: None,
            target_code: None,
        };
        assert!(outcome.validate().is_err());
    }

    #[test]
    fn accepts_opaque_ids_without_interpreting_their_format() {
        for value in ["module/example:v1", "0174c8f0-opaque", "идентификатор"] {
            let id = OpaqueId::new(value).unwrap();
            assert_eq!(id.as_str(), value);
            assert_eq!(id.to_string(), value);
        }
    }

    #[test]
    fn rejects_empty_ids() {
        assert_eq!(OpaqueId::new(""), Err(IdError::Empty));
    }

    #[test]
    fn rejects_surrounding_whitespace() {
        assert_eq!(OpaqueId::new(" id"), Err(IdError::SurroundingWhitespace));
        assert_eq!(OpaqueId::new("id\n"), Err(IdError::SurroundingWhitespace));
    }

    #[test]
    fn rejects_ids_longer_than_128_utf8_bytes() {
        assert_eq!(OpaqueId::new("é".repeat(65)), Err(IdError::TooLong));
    }

    #[test]
    fn rejects_embedded_control_characters() {
        assert_eq!(
            OpaqueId::new("module\u{7f}id"),
            Err(IdError::ControlCharacter)
        );
    }

    #[test]
    fn serde_round_trip_keeps_the_opaque_string() {
        let id = OpaqueId::new("opaque-id").unwrap();
        let json = serde_json::to_string(&id).unwrap();
        let decoded: OpaqueId = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, id);
    }

    #[test]
    fn serde_deserialization_applies_id_validation() {
        for json in ["\"\"", "\" padded\"", "\"bad\\nvalue\""] {
            assert!(serde_json::from_str::<OpaqueId>(json).is_err());
        }
    }
}
