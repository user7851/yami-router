use std::fmt;

use crate::{
    CauseCategory, ExecutionKnowledge, JsonPayload, OutcomeKind, PayloadDigest, TerminalOutcome,
};
use router_protocol::v1 as wire;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ValidationError {
    SuccessRequiresCompletedExecution,
    KnownOutcomeRequiresCause,
    UnknownRequiresCauseAndPossibleExecution,
}

impl fmt::Display for ValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::SuccessRequiresCompletedExecution => {
                "succeeded outcome requires no cause and completed execution"
            }
            Self::KnownOutcomeRequiresCause => "failed or cancelled outcome requires a cause",
            Self::UnknownRequiresCauseAndPossibleExecution => {
                "unknown outcome requires a cause and possibly_started execution"
            }
        };
        formatter.write_str(message)
    }
}

pub(crate) fn validate_outcome(
    outcome: OutcomeKind,
    cause: Option<CauseCategory>,
    execution: ExecutionKnowledge,
) -> Result<(), ValidationError> {
    match (outcome, cause, execution) {
        (OutcomeKind::Succeeded, None, ExecutionKnowledge::Completed) => Ok(()),
        (OutcomeKind::Succeeded, _, _) => Err(ValidationError::SuccessRequiresCompletedExecution),
        (OutcomeKind::Unknown, Some(_), ExecutionKnowledge::PossiblyStarted) => Ok(()),
        (OutcomeKind::Unknown, _, _) => {
            Err(ValidationError::UnknownRequiresCauseAndPossibleExecution)
        }
        (OutcomeKind::Failed | OutcomeKind::Cancelled, None, _) => {
            Err(ValidationError::KnownOutcomeRequiresCause)
        }
        (OutcomeKind::Failed | OutcomeKind::Cancelled, Some(_), _) => Ok(()),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WireMappingError {
    UnknownOutcome(i32),
    UnknownCause(i32),
    UnknownExecution(i32),
    UnspecifiedOutcome,
    UnspecifiedCause,
    UnspecifiedExecution,
    CauseNotRepresentable(CauseCategory),
    InvalidDiagnosticId,
    InvalidTerminalSemantics,
    UnexpectedCauseForOutcome,
}

impl fmt::Display for WireMappingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownOutcome(value) => write!(formatter, "unknown wire outcome value: {value}"),
            Self::UnknownCause(value) => write!(formatter, "unknown wire cause value: {value}"),
            Self::UnknownExecution(value) => {
                write!(formatter, "unknown wire execution value: {value}")
            }
            Self::UnspecifiedOutcome => formatter.write_str("wire outcome is unspecified"),
            Self::UnspecifiedCause => formatter.write_str("wire cause is unspecified"),
            Self::UnspecifiedExecution => formatter.write_str("wire execution is unspecified"),
            Self::CauseNotRepresentable(cause) => {
                write!(formatter, "domain cause {cause:?} has no wire enum value")
            }
            Self::InvalidDiagnosticId => formatter.write_str("wire diagnostic ID is invalid"),
            Self::InvalidTerminalSemantics => {
                formatter.write_str("wire terminal semantics are invalid")
            }
            Self::UnexpectedCauseForOutcome => {
                formatter.write_str("wire succeeded outcome must not specify a cause")
            }
        }
    }
}

impl std::error::Error for WireMappingError {}

impl From<OutcomeKind> for wire::OutcomeKind {
    fn from(value: OutcomeKind) -> Self {
        match value {
            OutcomeKind::Succeeded => Self::Succeeded,
            OutcomeKind::Failed => Self::Failed,
            OutcomeKind::Cancelled => Self::Cancelled,
            OutcomeKind::Unknown => Self::Unknown,
        }
    }
}

impl TryFrom<i32> for OutcomeKind {
    type Error = WireMappingError;

    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match wire::OutcomeKind::try_from(value) {
            Ok(wire::OutcomeKind::Succeeded) => Ok(Self::Succeeded),
            Ok(wire::OutcomeKind::Failed) => Ok(Self::Failed),
            Ok(wire::OutcomeKind::Cancelled) => Ok(Self::Cancelled),
            Ok(wire::OutcomeKind::Unknown) => Ok(Self::Unknown),
            Ok(wire::OutcomeKind::OutcomeUnspecified) => Err(WireMappingError::UnspecifiedOutcome),
            Err(_) => Err(WireMappingError::UnknownOutcome(value)),
        }
    }
}

impl From<ExecutionKnowledge> for wire::ExecutionKnowledge {
    fn from(value: ExecutionKnowledge) -> Self {
        match value {
            ExecutionKnowledge::NotStarted => Self::NotStarted,
            ExecutionKnowledge::PossiblyStarted => Self::PossiblyStarted,
            ExecutionKnowledge::Completed => Self::Completed,
            ExecutionKnowledge::NotApplicable => Self::NotApplicable,
        }
    }
}

impl TryFrom<i32> for ExecutionKnowledge {
    type Error = WireMappingError;

    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match wire::ExecutionKnowledge::try_from(value) {
            Ok(wire::ExecutionKnowledge::NotStarted) => Ok(Self::NotStarted),
            Ok(wire::ExecutionKnowledge::PossiblyStarted) => Ok(Self::PossiblyStarted),
            Ok(wire::ExecutionKnowledge::Completed) => Ok(Self::Completed),
            Ok(wire::ExecutionKnowledge::NotApplicable) => Ok(Self::NotApplicable),
            Ok(wire::ExecutionKnowledge::Unspecified) => {
                Err(WireMappingError::UnspecifiedExecution)
            }
            Err(_) => Err(WireMappingError::UnknownExecution(value)),
        }
    }
}

impl TryFrom<CauseCategory> for wire::CauseCategory {
    type Error = WireMappingError;

    fn try_from(value: CauseCategory) -> Result<Self, Self::Error> {
        Ok(match value {
            CauseCategory::InvalidInput => Self::InvalidInput,
            CauseCategory::Unsupported => Self::Unsupported,
            CauseCategory::PermissionDenied => Self::PermissionDenied,
            CauseCategory::RouteNotFound => Self::RouteNotFound,
            CauseCategory::AmbiguousRoute => Self::AmbiguousRoute,
            CauseCategory::ConfigurationError => Self::ConfigurationError,
            CauseCategory::Unavailable => Self::Unavailable,
            CauseCategory::ResourceExhausted => Self::ResourceExhausted,
            CauseCategory::Deadline => Self::Deadline,
            CauseCategory::Cancelled => Self::CancelledCause,
            CauseCategory::ModuleError => Self::ModuleError,
            CauseCategory::ProviderError => Self::ProviderError,
            CauseCategory::ProtocolError => Self::ProtocolError,
            CauseCategory::TransportLost => Self::TransportLost,
            CauseCategory::RouterShutdown => Self::RouterShutdown,
            CauseCategory::RouterFailure => Self::RouterFailure,
            CauseCategory::InternalError => Self::InternalError,
            CauseCategory::ResultExpired => Self::ResultExpired,
            CauseCategory::EventGap => Self::EventGap,
        })
    }
}

impl TryFrom<i32> for CauseCategory {
    type Error = WireMappingError;

    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match wire::CauseCategory::try_from(value) {
            Ok(wire::CauseCategory::InvalidInput) => Ok(Self::InvalidInput),
            Ok(wire::CauseCategory::Unsupported) => Ok(Self::Unsupported),
            Ok(wire::CauseCategory::PermissionDenied) => Ok(Self::PermissionDenied),
            Ok(wire::CauseCategory::RouteNotFound) => Ok(Self::RouteNotFound),
            Ok(wire::CauseCategory::AmbiguousRoute) => Ok(Self::AmbiguousRoute),
            Ok(wire::CauseCategory::ConfigurationError) => Ok(Self::ConfigurationError),
            Ok(wire::CauseCategory::Unavailable) => Ok(Self::Unavailable),
            Ok(wire::CauseCategory::ResourceExhausted) => Ok(Self::ResourceExhausted),
            Ok(wire::CauseCategory::Deadline) => Ok(Self::Deadline),
            Ok(wire::CauseCategory::CancelledCause) => Ok(Self::Cancelled),
            Ok(wire::CauseCategory::ModuleError) => Ok(Self::ModuleError),
            Ok(wire::CauseCategory::ProviderError) => Ok(Self::ProviderError),
            Ok(wire::CauseCategory::ProtocolError) => Ok(Self::ProtocolError),
            Ok(wire::CauseCategory::TransportLost) => Ok(Self::TransportLost),
            Ok(wire::CauseCategory::RouterShutdown) => Ok(Self::RouterShutdown),
            Ok(wire::CauseCategory::RouterFailure) => Ok(Self::RouterFailure),
            Ok(wire::CauseCategory::InternalError) => Ok(Self::InternalError),
            Ok(wire::CauseCategory::ResultExpired) => Ok(Self::ResultExpired),
            Ok(wire::CauseCategory::EventGap) => Ok(Self::EventGap),
            Ok(wire::CauseCategory::CauseUnspecified) => Err(WireMappingError::UnspecifiedCause),
            Err(_) => Err(WireMappingError::UnknownCause(value)),
        }
    }
}

impl From<&wire::JsonPayload> for JsonPayload {
    fn from(value: &wire::JsonPayload) -> Self {
        Self {
            utf8_json: value.utf8_json.clone(),
            schema_id: value.schema_id.clone(),
            schema_profile: value.schema_profile.clone(),
            schema_digest: value.schema_digest.as_ref().map(Into::into),
        }
    }
}

impl From<&wire::Digest> for PayloadDigest {
    fn from(value: &wire::Digest) -> Self {
        Self {
            algorithm: value.algorithm.clone(),
            value: value.value.clone(),
        }
    }
}

impl From<&JsonPayload> for wire::JsonPayload {
    fn from(value: &JsonPayload) -> Self {
        Self {
            utf8_json: value.utf8_json.clone(),
            schema_id: value.schema_id.clone(),
            schema_profile: value.schema_profile.clone(),
            schema_digest: value.schema_digest.as_ref().map(Into::into),
        }
    }
}

impl From<&PayloadDigest> for wire::Digest {
    fn from(value: &PayloadDigest) -> Self {
        Self {
            algorithm: value.algorithm.clone(),
            value: value.value.clone(),
        }
    }
}

impl TryFrom<&wire::TerminalOutcome> for TerminalOutcome {
    type Error = WireMappingError;

    fn try_from(value: &wire::TerminalOutcome) -> Result<Self, Self::Error> {
        let outcome = OutcomeKind::try_from(value.outcome)?;
        let execution = ExecutionKnowledge::try_from(value.execution)?;
        let cause = if outcome == OutcomeKind::Succeeded {
            if value.cause != wire::CauseCategory::CauseUnspecified as i32 {
                CauseCategory::try_from(value.cause)?;
                return Err(WireMappingError::UnexpectedCauseForOutcome);
            }
            None
        } else {
            Some(CauseCategory::try_from(value.cause)?)
        };
        let result = if value.diagnostic_id.is_empty() {
            None
        } else {
            Some(
                crate::OpaqueId::new(value.diagnostic_id.clone())
                    .map_err(|_| WireMappingError::InvalidDiagnosticId)?,
            )
        };
        let terminal = Self {
            outcome,
            cause,
            execution,
            result: value.result.as_ref().map(Into::into),
            safe_message: (!value.safe_message.is_empty()).then(|| value.safe_message.clone()),
            diagnostic_id: result,
            retry_hint: value.retry_hint,
            target_code_namespace: (!value.target_code_namespace.is_empty())
                .then(|| value.target_code_namespace.clone()),
            target_code: (!value.target_code.is_empty()).then(|| value.target_code.clone()),
        };
        terminal
            .validate()
            .map_err(|_| WireMappingError::InvalidTerminalSemantics)?;
        Ok(terminal)
    }
}

impl TryFrom<&TerminalOutcome> for wire::TerminalOutcome {
    type Error = WireMappingError;

    fn try_from(value: &TerminalOutcome) -> Result<Self, Self::Error> {
        value
            .validate()
            .map_err(|_| WireMappingError::InvalidTerminalSemantics)?;
        let outcome = wire::OutcomeKind::from(value.outcome) as i32;
        let execution = wire::ExecutionKnowledge::from(value.execution) as i32;
        let cause = match value.cause {
            Some(cause) => wire::CauseCategory::try_from(cause)? as i32,
            None => wire::CauseCategory::CauseUnspecified as i32,
        };
        Ok(Self {
            outcome,
            cause,
            execution,
            result: value.result.as_ref().map(Into::into),
            safe_message: value.safe_message.clone().unwrap_or_default(),
            diagnostic_id: value
                .diagnostic_id
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default(),
            retry_hint: value.retry_hint,
            target_code_namespace: value.target_code_namespace.clone().unwrap_or_default(),
            target_code: value.target_code.clone().unwrap_or_default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{WireMappingError, validate_outcome};
    use crate::{CauseCategory, ExecutionKnowledge, OutcomeKind, TerminalOutcome};
    use router_protocol::v1;

    #[test]
    fn outcome_and_execution_enums_map_both_ways() {
        let outcomes = [
            (OutcomeKind::Succeeded, v1::OutcomeKind::Succeeded),
            (OutcomeKind::Failed, v1::OutcomeKind::Failed),
            (OutcomeKind::Cancelled, v1::OutcomeKind::Cancelled),
            (OutcomeKind::Unknown, v1::OutcomeKind::Unknown),
        ];
        for (domain, wire) in outcomes {
            assert_eq!(v1::OutcomeKind::from(domain), wire);
            assert_eq!(OutcomeKind::try_from(wire as i32), Ok(domain));
        }

        let executions = [
            (
                ExecutionKnowledge::NotStarted,
                v1::ExecutionKnowledge::NotStarted,
            ),
            (
                ExecutionKnowledge::PossiblyStarted,
                v1::ExecutionKnowledge::PossiblyStarted,
            ),
            (
                ExecutionKnowledge::Completed,
                v1::ExecutionKnowledge::Completed,
            ),
            (
                ExecutionKnowledge::NotApplicable,
                v1::ExecutionKnowledge::NotApplicable,
            ),
        ];
        for (domain, wire) in executions {
            assert_eq!(v1::ExecutionKnowledge::from(domain), wire);
            assert_eq!(ExecutionKnowledge::try_from(wire as i32), Ok(domain));
        }
    }

    #[test]
    fn every_wire_cause_has_an_explicit_domain_mapping() {
        let causes = [
            (CauseCategory::InvalidInput, v1::CauseCategory::InvalidInput),
            (CauseCategory::Unsupported, v1::CauseCategory::Unsupported),
            (
                CauseCategory::PermissionDenied,
                v1::CauseCategory::PermissionDenied,
            ),
            (
                CauseCategory::RouteNotFound,
                v1::CauseCategory::RouteNotFound,
            ),
            (
                CauseCategory::AmbiguousRoute,
                v1::CauseCategory::AmbiguousRoute,
            ),
            (
                CauseCategory::ConfigurationError,
                v1::CauseCategory::ConfigurationError,
            ),
            (CauseCategory::Unavailable, v1::CauseCategory::Unavailable),
            (
                CauseCategory::ResourceExhausted,
                v1::CauseCategory::ResourceExhausted,
            ),
            (CauseCategory::Deadline, v1::CauseCategory::Deadline),
            (CauseCategory::ModuleError, v1::CauseCategory::ModuleError),
            (
                CauseCategory::ProviderError,
                v1::CauseCategory::ProviderError,
            ),
            (
                CauseCategory::ProtocolError,
                v1::CauseCategory::ProtocolError,
            ),
            (
                CauseCategory::TransportLost,
                v1::CauseCategory::TransportLost,
            ),
            (
                CauseCategory::RouterShutdown,
                v1::CauseCategory::RouterShutdown,
            ),
            (
                CauseCategory::RouterFailure,
                v1::CauseCategory::RouterFailure,
            ),
            (
                CauseCategory::InternalError,
                v1::CauseCategory::InternalError,
            ),
            (
                CauseCategory::ResultExpired,
                v1::CauseCategory::ResultExpired,
            ),
            (CauseCategory::EventGap, v1::CauseCategory::EventGap),
            (CauseCategory::Cancelled, v1::CauseCategory::CancelledCause),
        ];
        for (domain, wire) in causes {
            assert_eq!(v1::CauseCategory::try_from(domain), Ok(wire));
            assert_eq!(CauseCategory::try_from(wire as i32), Ok(domain));
        }
    }

    #[test]
    fn shared_semantic_fixtures_validate_outcomes_and_retry_policy() {
        #[derive(serde::Deserialize)]
        struct Fixture {
            name: String,
            outcome: OutcomeKind,
            cause: Option<CauseCategory>,
            execution: ExecutionKnowledge,
            retry_hint: bool,
            automatic_retry: bool,
            semantic_case: Option<String>,
        }

        let fixtures: Vec<Fixture> = serde_json::from_str(include_str!(
            "../../../development/fixtures/outcome-semantics.json"
        ))
        .unwrap();
        assert_eq!(fixtures.len(), 6);
        let c06 = fixtures
            .iter()
            .find(|fixture| fixture.semantic_case.as_deref() == Some("C-06"))
            .expect("shared fixtures must include C-06");
        assert!(c06.retry_hint);
        assert!(!c06.automatic_retry);
        for fixture in fixtures {
            let validation = validate_outcome(fixture.outcome, fixture.cause, fixture.execution);
            assert!(validation.is_ok(), "{}: {validation:?}", fixture.name);
            if fixture.outcome == OutcomeKind::Unknown {
                assert!(fixture.retry_hint);
                assert!(!fixture.automatic_retry);
            }
        }
    }

    #[test]
    fn terminal_wire_mapping_preserves_payload_and_optional_opaque_diagnostics() {
        let wire = v1::TerminalOutcome {
            outcome: v1::OutcomeKind::Failed as i32,
            cause: v1::CauseCategory::ModuleError as i32,
            execution: v1::ExecutionKnowledge::Completed as i32,
            result: Some(v1::JsonPayload {
                utf8_json: br#"{"ok":false}"#.to_vec(),
                schema_id: "result-v1".to_owned(),
                schema_profile: "router-json-schema-1".to_owned(),
                schema_digest: None,
            }),
            safe_message: "target rejected request".to_owned(),
            diagnostic_id: "diag/external-1".to_owned(),
            retry_hint: false,
            target_code_namespace: "vendor".to_owned(),
            target_code: "E42".to_owned(),
        };
        let domain = TerminalOutcome::try_from(&wire).unwrap();
        assert_eq!(
            domain.diagnostic_id.as_ref().unwrap().as_str(),
            "diag/external-1"
        );
        assert_eq!(domain.target_code_namespace.as_deref(), Some("vendor"));
        assert_eq!(domain.target_code.as_deref(), Some("E42"));
        let encoded = v1::TerminalOutcome::try_from(&domain).unwrap();
        assert_eq!(encoded.result, wire.result);
        assert_eq!(encoded.target_code_namespace, "vendor");
    }

    #[test]
    fn unknown_and_unspecified_wire_values_are_diagnostic_errors() {
        assert_eq!(
            OutcomeKind::try_from(0),
            Err(WireMappingError::UnspecifiedOutcome)
        );
        assert_eq!(
            OutcomeKind::try_from(999),
            Err(WireMappingError::UnknownOutcome(999))
        );
        assert_eq!(
            CauseCategory::try_from(0),
            Err(WireMappingError::UnspecifiedCause)
        );
        assert_eq!(
            CauseCategory::try_from(999),
            Err(WireMappingError::UnknownCause(999))
        );
        assert_eq!(
            ExecutionKnowledge::try_from(0),
            Err(WireMappingError::UnspecifiedExecution)
        );
        assert_eq!(
            ExecutionKnowledge::try_from(999),
            Err(WireMappingError::UnknownExecution(999))
        );
    }
}
