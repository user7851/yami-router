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

macro_rules! define_id_type {
    ($name:ident) => {
        #[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(OpaqueId);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, IdError> {
                OpaqueId::new(value).map(Self)
            }

            pub fn as_str(&self) -> &str {
                self.0.as_str()
            }

            pub fn into_opaque(self) -> OpaqueId {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(self.as_str())
            }
        }

        impl std::str::FromStr for $name {
            type Err = IdError;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::new(value)
            }
        }

        impl From<$name> for OpaqueId {
            fn from(value: $name) -> Self {
                value.0
            }
        }
    };
}

define_id_type!(ModuleId);
define_id_type!(GenerationId);
define_id_type!(RuntimeId);
define_id_type!(InvocationId);
define_id_type!(RequestId);
define_id_type!(TaskId);
define_id_type!(EventId);
define_id_type!(TransferId);
define_id_type!(BranchId);
define_id_type!(BranchGroupId);
define_id_type!(DiagnosticId);
define_id_type!(RouterInstanceId);
define_id_type!(ConnectionNonce);

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct CausalContext {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime_id: Option<RuntimeId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_invocation_id: Option<InvocationId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_task_id: Option<TaskId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub traceparent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deadline_unix_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_budget_ms: Option<u32>,
}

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
pub struct PayloadDigest {
    pub algorithm: String,
    pub value: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct JsonPayload {
    pub utf8_json: Vec<u8>,
    pub schema_id: String,
    pub schema_profile: String,
    pub schema_digest: Option<PayloadDigest>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct TerminalOutcome {
    pub outcome: OutcomeKind,
    pub cause: Option<CauseCategory>,
    pub execution: ExecutionKnowledge,
    pub result: Option<JsonPayload>,
    pub safe_message: Option<String>,
    pub diagnostic_id: Option<OpaqueId>,
    pub retry_hint: bool,
    pub target_code_namespace: Option<String>,
    pub target_code: Option<String>,
}

impl<'de> Deserialize<'de> for TerminalOutcome {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Fields {
            outcome: OutcomeKind,
            cause: Option<CauseCategory>,
            execution: ExecutionKnowledge,
            result: Option<JsonPayload>,
            safe_message: Option<String>,
            diagnostic_id: Option<OpaqueId>,
            retry_hint: bool,
            target_code_namespace: Option<String>,
            target_code: Option<String>,
        }

        let fields = Fields::deserialize(deserializer)?;
        let value = Self {
            outcome: fields.outcome,
            cause: fields.cause,
            execution: fields.execution,
            result: fields.result,
            safe_message: fields.safe_message,
            diagnostic_id: fields.diagnostic_id,
            retry_hint: fields.retry_hint,
            target_code_namespace: fields.target_code_namespace,
            target_code: fields.target_code,
        };
        value.validate().map_err(serde::de::Error::custom)?;
        Ok(value)
    }
}

impl TerminalOutcome {
    pub fn validate(&self) -> Result<(), TerminalOutcomeError> {
        outcome::validate_outcome(self.outcome, self.cause, self.execution)
            .map_err(TerminalOutcomeError::from)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalOutcomeError {
    InvalidSuccess,
    InvalidUnknown,
    MissingCause,
    InvalidExecutionKnowledge,
}

impl fmt::Display for TerminalOutcomeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::InvalidSuccess => "succeeded outcome requires no cause and completed execution",
            Self::InvalidUnknown => {
                "unknown outcome requires a cause and possibly_started execution"
            }
            Self::MissingCause => "failed or cancelled outcome requires a cause",
            Self::InvalidExecutionKnowledge => {
                "execution knowledge is inconsistent with terminal outcome"
            }
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for TerminalOutcomeError {}

mod diagnostics;
pub use diagnostics::{
    BranchGroupDiagnostic, ChildDiagnostic, DEFAULT_DIAGNOSTIC_BUFFER_CAPACITY, DiagnosticBuffer,
    DiagnosticBufferError, DiagnosticCategory, DiagnosticCounters, DiagnosticEvent, DiagnosticJoin,
    DiagnosticJoinPolicy, DiagnosticKind, DiagnosticOverflowPolicy, DiagnosticPush, DiagnosticSink,
    DiagnosticSnapshot, MAX_DIAGNOSTIC_BUFFER_CAPACITY, SafeDiagnosticCategory,
    SafeDiagnosticEvent, SafeDiagnosticKind,
};

mod outcome;
pub use outcome::WireMappingError;

mod invocation;
pub use invocation::{
    BoundedEventBuffer, BufferedEvent, CancellationReason, DEFAULT_CANCELLATION_GRACE,
    DEFAULT_STREAM_BUFFER_BYTES, DEFAULT_STREAM_BUFFER_EVENTS, InvocationAction,
    InvocationLifecycle, InvocationStage, InvocationTiming, InvocationTransitionError,
    StreamBufferError, TerminalDisposition,
};

mod version;
pub use version::{ProtocolVersion, ProtocolVersionRange, VersionNegotiationError};

mod descriptor;
pub use descriptor::{
    AcceptedDescriptor, DescriptorPolicy, DescriptorValidationError, ExtensionVersion,
    ModuleDescriptor,
};

mod handshake;
pub use handshake::{
    HandshakeAck, HandshakeValidationError, ReadyError, ValidatedHandshake, validate_handshake,
};

mod health;
pub use health::{ModuleHealth, ModuleHealthState};

mod schema;
pub use schema::{
    AdmittedGeneration, CAUSAL_WORK_PROFILE_ID, CAUSAL_WORK_PROFILE_VERSION,
    CAUSAL_WORK_STATUS_PROFILE_ID, CAUSAL_WORK_STATUS_PROFILE_VERSION, ConnectAdmission,
    ConnectAdmissionError, DispatchValidationError, GenerationSchemas, OPERATION_ITEMS_PROFILE_ID,
    OPERATION_ITEMS_PROFILE_VERSION, ORDERED_SOURCE_PROFILE_ID, ORDERED_SOURCE_PROFILE_VERSION,
    OperationMetadata, PayloadRole, PayloadValidationError, ROUTE_CANCEL_PROFILE_ID,
    ROUTE_CANCEL_PROFILE_VERSION, SchemaAdmissionError, SchemaDocument, ValidatedJsonPayload,
    admit_wire_handshake, handshake_ack_from_wire, schemas_from_descriptor,
};

mod runtime;
pub use runtime::{
    ConnectRuntime, ConnectRuntimeUpdate, InvocationOutputMode, InvocationUpdate,
    RuntimeDiagnostic, RuntimeDiagnosticKind, RuntimeFrameError, RuntimeServerEvent,
};

mod transfer;
pub use transfer::{
    CompleteTransfer, TransferError, TransferLifecycle, TransferLimits, TransferOpenMetadata,
    TransferPhase,
};

impl From<outcome::ValidationError> for TerminalOutcomeError {
    fn from(error: outcome::ValidationError) -> Self {
        match error {
            outcome::ValidationError::SuccessRequiresCompletedExecution => Self::InvalidSuccess,
            outcome::ValidationError::KnownOutcomeRequiresCause => Self::MissingCause,
            outcome::ValidationError::UnknownRequiresCauseAndPossibleExecution => {
                Self::InvalidUnknown
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BranchGroupId, BranchId, CausalContext, CauseCategory, ConnectionNonce, DiagnosticId,
        EventId, ExecutionKnowledge, GenerationId, IdError, InvocationId, ModuleId, OpaqueId,
        OutcomeKind, RequestId, RouterInstanceId, RuntimeId, TaskId, TerminalOutcome, TransferId,
    };

    #[test]
    fn id_types_are_distinct_and_share_opaque_validation() {
        let module_id = ModuleId::new("module:alpha").unwrap();
        let invocation_id = InvocationId::new("module:alpha").unwrap();
        assert_eq!(module_id.as_str(), invocation_id.as_str());
        assert_eq!(module_id.to_string(), "module:alpha");
        assert_eq!(module_id.into_opaque().as_str(), "module:alpha");

        let rejected = [
            GenerationId::new("").is_err(),
            RuntimeId::new(" padded").is_err(),
            RequestId::new("x".repeat(129)).is_err(),
            TaskId::new("bad\u{7f}id").is_err(),
            EventId::new("\n").is_err(),
            TransferId::new(" ").is_err(),
            BranchId::new("bad\u{1f}id").is_err(),
            BranchGroupId::new("\t").is_err(),
            DiagnosticId::new("\u{0}").is_err(),
            RouterInstanceId::new(" ").is_err(),
            ConnectionNonce::new("").is_err(),
        ];
        assert!(rejected.into_iter().all(|is_err| is_err));

        let error = ModuleId::new(" ").unwrap_err();
        assert_eq!(error, IdError::SurroundingWhitespace);
    }

    #[test]
    fn typed_ids_serde_as_strings_and_validate_during_decode() {
        let generation_id = GenerationId::new("epoch/7").unwrap();
        let json = serde_json::to_string(&generation_id).unwrap();
        assert_eq!(json, "\"epoch/7\"");
        assert_eq!(
            serde_json::from_str::<GenerationId>(&json).unwrap(),
            generation_id
        );
        assert!(serde_json::from_str::<GenerationId>("\" padded\"").is_err());
    }

    #[test]
    fn causal_context_keeps_optional_causal_references_distinct() {
        let context = CausalContext {
            runtime_id: Some(RuntimeId::new("runtime-1").unwrap()),
            parent_invocation_id: Some(InvocationId::new("invoke-1").unwrap()),
            parent_task_id: Some(TaskId::new("task-1").unwrap()),
            traceparent: Some("00-trace-span-01".to_owned()),
            deadline_unix_ms: Some(1_800_000_000_000),
            remaining_budget_ms: Some(250),
        };
        let json = serde_json::to_value(&context).unwrap();
        assert_eq!(json["runtime_id"], "runtime-1");
        assert_eq!(json["parent_invocation_id"], "invoke-1");
        assert_eq!(json["parent_task_id"], "task-1");
        assert_eq!(
            serde_json::from_value::<CausalContext>(json).unwrap(),
            context
        );

        let empty = serde_json::to_value(CausalContext::default()).unwrap();
        assert!(empty.as_object().unwrap().is_empty());
    }

    #[test]
    fn terminal_outcome_round_trips_snake_case_semantics() {
        let outcome = TerminalOutcome {
            outcome: OutcomeKind::Unknown,
            cause: Some(CauseCategory::TransportLost),
            execution: ExecutionKnowledge::PossiblyStarted,
            result: None,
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
            result: None,
            safe_message: None,
            diagnostic_id: None,
            retry_hint: true,
            target_code_namespace: None,
            target_code: None,
        };
        assert!(outcome.validate().is_err());
        let invalid_json = serde_json::json!({
            "outcome": "succeeded",
            "cause": "transport_lost",
            "execution": "possibly_started",
            "retry_hint": false
        });
        assert!(serde_json::from_value::<TerminalOutcome>(invalid_json).is_err());

        let outcome = TerminalOutcome {
            outcome: OutcomeKind::Failed,
            cause: None,
            execution: ExecutionKnowledge::NotStarted,
            result: None,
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
