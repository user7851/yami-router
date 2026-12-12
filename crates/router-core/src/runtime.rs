use std::collections::HashMap;
use std::fmt;

use router_protocol::v1 as wire;
use router_protocol::v1::server_frame::Body;

use crate::{
    ConnectAdmission, ConnectAdmissionError, InvocationId, InvocationLifecycle, InvocationStage,
    JsonPayload, PayloadRole, TerminalDisposition, TerminalOutcome, WireMappingError,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvocationOutputMode {
    Unary,
    Events,
    Items,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuntimeFrameError {
    Admission(ConnectAdmissionError),
    UnexpectedFrameBody,
    UnknownInvocation,
    DuplicateInvocation,
    InvalidTransition,
    UnexpectedEventForOutputMode,
    InvalidEventSequence,
    InvalidOperationEvent,
    UnsupportedRuntimeFrame,
    InvalidTerminal(WireMappingError),
    InvalidTerminalPayload(crate::PayloadValidationError),
    InvalidPayload(crate::PayloadValidationError),
}

impl fmt::Display for RuntimeFrameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Admission(error) => error.fmt(formatter),
            Self::UnexpectedFrameBody => {
                formatter.write_str("runtime server frame body is not supported by this processor")
            }
            Self::UnknownInvocation => {
                formatter.write_str("runtime server frame references an unknown invocation")
            }
            Self::DuplicateInvocation => {
                formatter.write_str("invocation ID is already registered on this generation")
            }
            Self::InvalidTransition => {
                formatter.write_str("runtime server frame is invalid for the invocation state")
            }
            Self::UnexpectedEventForOutputMode => {
                formatter.write_str("operation event is not allowed by the invocation output mode")
            }
            Self::InvalidEventSequence => {
                formatter.write_str("operation event sequence is duplicate or out of order")
            }
            Self::InvalidOperationEvent => {
                formatter.write_str("operation event lacks required fields or has an invalid body")
            }
            Self::UnsupportedRuntimeFrame => formatter
                .write_str("runtime server frame body is not implemented by this processor"),
            Self::InvalidTerminal(error) => error.fmt(formatter),
            Self::InvalidTerminalPayload(error) => error.fmt(formatter),
            Self::InvalidPayload(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for RuntimeFrameError {}

#[derive(Clone, Debug, PartialEq)]
pub enum ConnectRuntimeUpdate {
    HandshakeProgress { ready: bool },
    Server(RuntimeServerEvent),
    Invocation(InvocationUpdate),
}

#[derive(Clone, Debug, PartialEq)]
pub enum RuntimeServerEvent {
    Heartbeat(wire::Heartbeat),
    ProtocolError(wire::ProtocolError),
    ShutdownAck(wire::ShutdownAck),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeDiagnosticKind {
    UnknownInvocation,
    DuplicateAccepted,
    DuplicateStarted,
    EventAfterTerminal,
    DuplicateTerminal,
    ConflictingLateTerminal,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeDiagnostic {
    pub kind: RuntimeDiagnosticKind,
    pub invocation_id: Option<InvocationId>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum InvocationUpdate {
    Diagnostic(RuntimeDiagnostic),
    Accepted(InvocationId),
    Started(InvocationId),
    OperationEvent {
        invocation_id: InvocationId,
        sequence: u64,
        event_kind: String,
        payload: Option<JsonPayload>,
        data: Vec<wire::DataPart>,
    },
    Terminal {
        invocation_id: InvocationId,
        outcome: TerminalOutcome,
        disposition: TerminalDisposition,
    },
}

#[derive(Clone, Debug)]
struct TrackedInvocation {
    operation_id: String,
    output_mode: InvocationOutputMode,
    lifecycle: InvocationLifecycle,
    last_event_sequence: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct ConnectRuntime {
    admission: ConnectAdmission,
    invocations: HashMap<InvocationId, TrackedInvocation>,
}

impl ConnectRuntime {
    pub fn new(admission: ConnectAdmission) -> Self {
        Self {
            admission,
            invocations: HashMap::new(),
        }
    }

    pub fn admission(&self) -> &ConnectAdmission {
        &self.admission
    }

    pub fn admission_mut(&mut self) -> &mut ConnectAdmission {
        &mut self.admission
    }

    pub fn register_dispatched_invocation(
        &mut self,
        invocation_id: InvocationId,
        operation_id: impl Into<String>,
        output_mode: InvocationOutputMode,
    ) -> Result<(), RuntimeFrameError> {
        if !self.admission.is_ready() {
            return Err(RuntimeFrameError::InvalidTransition);
        }
        if self.invocations.contains_key(&invocation_id) {
            return Err(RuntimeFrameError::DuplicateInvocation);
        }
        let mut lifecycle = InvocationLifecycle::new();
        lifecycle
            .queue()
            .and_then(|()| lifecycle.dispatch())
            .map_err(|_| RuntimeFrameError::InvalidTransition)?;
        self.invocations.insert(
            invocation_id,
            TrackedInvocation {
                operation_id: operation_id.into(),
                output_mode,
                lifecycle,
                last_event_sequence: None,
            },
        );
        Ok(())
    }

    pub fn process_server_frame(
        &mut self,
        frame: wire::ServerFrame,
    ) -> Result<ConnectRuntimeUpdate, RuntimeFrameError> {
        if !self.admission.is_ready() {
            self.admission
                .accept_server_frame(frame)
                .map_err(RuntimeFrameError::Admission)?;
            return Ok(ConnectRuntimeUpdate::HandshakeProgress {
                ready: self.admission.is_ready(),
            });
        }
        let frame = self
            .admission
            .validate_runtime_server_frame(frame)
            .map_err(RuntimeFrameError::Admission)?;
        let Some(body) = frame.body else {
            return Err(RuntimeFrameError::UnexpectedFrameBody);
        };
        let result = match body {
            Body::Heartbeat(value) => Ok(ConnectRuntimeUpdate::Server(
                RuntimeServerEvent::Heartbeat(value),
            )),
            Body::ProtocolError(value) => {
                let fatal = value.fatal_connection;
                let update = ConnectRuntimeUpdate::Server(RuntimeServerEvent::ProtocolError(value));
                if fatal {
                    self.admission.fail();
                }
                Ok(update)
            }
            Body::ShutdownAck(value) => Ok(ConnectRuntimeUpdate::Server(
                RuntimeServerEvent::ShutdownAck(value),
            )),
            Body::Accepted(value) => self.accepted(value).map(ConnectRuntimeUpdate::Invocation),
            Body::Started(value) => self.started(value).map(ConnectRuntimeUpdate::Invocation),
            Body::OperationEvent(value) => self
                .operation_event(value)
                .map(ConnectRuntimeUpdate::Invocation),
            Body::Terminal(value) => self.terminal(value).map(ConnectRuntimeUpdate::Invocation),
            Body::HandshakeAck(_) | Body::Ready(_) => Err(RuntimeFrameError::UnexpectedFrameBody),
            _ => Err(RuntimeFrameError::UnsupportedRuntimeFrame),
        };
        if result.is_err() {
            self.admission.fail();
        }
        result
    }

    fn accepted(&mut self, value: wire::Accepted) -> Result<InvocationUpdate, RuntimeFrameError> {
        let id = invocation_id(value.invocation_id)?;
        let Some(tracked) = self.invocations.get_mut(&id) else {
            return Ok(diagnostic(
                RuntimeDiagnosticKind::UnknownInvocation,
                Some(id),
            ));
        };
        match tracked.lifecycle.stage() {
            InvocationStage::Dispatched => {
                tracked
                    .lifecycle
                    .accept()
                    .map_err(|_| RuntimeFrameError::InvalidTransition)?;
                Ok(InvocationUpdate::Accepted(id))
            }
            InvocationStage::Accepted => Ok(diagnostic(
                RuntimeDiagnosticKind::DuplicateAccepted,
                Some(id),
            )),
            InvocationStage::Running | InvocationStage::Terminal => Ok(diagnostic(
                RuntimeDiagnosticKind::DuplicateAccepted,
                Some(id),
            )),
            InvocationStage::Created | InvocationStage::Queued => {
                Err(RuntimeFrameError::InvalidTransition)
            }
        }
    }

    fn started(&mut self, value: wire::Started) -> Result<InvocationUpdate, RuntimeFrameError> {
        let id = invocation_id(value.invocation_id)?;
        let Some(tracked) = self.invocations.get_mut(&id) else {
            return Ok(diagnostic(
                RuntimeDiagnosticKind::UnknownInvocation,
                Some(id),
            ));
        };
        match tracked.lifecycle.stage() {
            InvocationStage::Dispatched | InvocationStage::Accepted => {
                tracked
                    .lifecycle
                    .start()
                    .map_err(|_| RuntimeFrameError::InvalidTransition)?;
                Ok(InvocationUpdate::Started(id))
            }
            InvocationStage::Running | InvocationStage::Terminal => Ok(diagnostic(
                RuntimeDiagnosticKind::DuplicateStarted,
                Some(id),
            )),
            InvocationStage::Created | InvocationStage::Queued => {
                Err(RuntimeFrameError::InvalidTransition)
            }
        }
    }

    fn operation_event(
        &mut self,
        value: wire::OperationEvent,
    ) -> Result<InvocationUpdate, RuntimeFrameError> {
        let id = invocation_id(value.invocation_id)?;
        let Some(tracked) = self.invocations.get_mut(&id) else {
            return Ok(diagnostic(
                RuntimeDiagnosticKind::UnknownInvocation,
                Some(id),
            ));
        };
        if tracked.lifecycle.stage() == InvocationStage::Terminal {
            return Ok(diagnostic(
                RuntimeDiagnosticKind::EventAfterTerminal,
                Some(id),
            ));
        }
        if tracked.output_mode == InvocationOutputMode::Unary {
            return Err(RuntimeFrameError::UnexpectedEventForOutputMode);
        }
        if value.event_kind.is_empty() || (value.payload.is_none() && value.data.is_empty()) {
            return Err(RuntimeFrameError::InvalidOperationEvent);
        }
        if !matches!(
            tracked.lifecycle.stage(),
            InvocationStage::Dispatched | InvocationStage::Accepted | InvocationStage::Running
        ) {
            return Err(RuntimeFrameError::InvalidTransition);
        }
        if tracked
            .last_event_sequence
            .is_some_and(|previous| value.sequence <= previous)
        {
            return Err(RuntimeFrameError::InvalidEventSequence);
        }
        let payload = value.payload.as_ref().map(JsonPayload::from);
        if let Some(payload) = &payload {
            let admitted = self
                .admission
                .admitted_generation()
                .ok_or(RuntimeFrameError::InvalidTransition)?;
            let role = if tracked.output_mode == InvocationOutputMode::Events {
                PayloadRole::Event
            } else {
                PayloadRole::Output
            };
            admitted
                .schemas()
                .validate_payload(&tracked.operation_id, role, payload)
                .map_err(RuntimeFrameError::InvalidPayload)?;
        }
        if tracked.lifecycle.stage() != InvocationStage::Running {
            tracked
                .lifecycle
                .start()
                .map_err(|_| RuntimeFrameError::InvalidTransition)?;
        }
        tracked.last_event_sequence = Some(value.sequence);
        Ok(InvocationUpdate::OperationEvent {
            invocation_id: id,
            sequence: value.sequence,
            event_kind: value.event_kind,
            payload,
            data: value.data,
        })
    }

    fn terminal(&mut self, value: wire::Terminal) -> Result<InvocationUpdate, RuntimeFrameError> {
        let id = invocation_id(value.invocation_id)?;
        let Some(tracked) = self.invocations.get_mut(&id) else {
            return Ok(diagnostic(
                RuntimeDiagnosticKind::UnknownInvocation,
                Some(id),
            ));
        };
        let previous_terminal = tracked.lifecycle.terminal().cloned();
        let wire_outcome = value
            .outcome
            .as_ref()
            .ok_or(RuntimeFrameError::InvalidTerminal(
                WireMappingError::InvalidTerminalSemantics,
            ))?;
        let outcome =
            TerminalOutcome::try_from(wire_outcome).map_err(RuntimeFrameError::InvalidTerminal)?;
        if let Some(payload) = &outcome.result {
            let admitted = self
                .admission
                .admitted_generation()
                .ok_or(RuntimeFrameError::InvalidTransition)?;
            admitted
                .schemas()
                .validate_payload(&tracked.operation_id, PayloadRole::Output, payload)
                .map_err(RuntimeFrameError::InvalidTerminalPayload)?;
        }
        if let Some(previous) = previous_terminal {
            let kind = if previous == outcome {
                RuntimeDiagnosticKind::DuplicateTerminal
            } else {
                RuntimeDiagnosticKind::ConflictingLateTerminal
            };
            return Ok(diagnostic(kind, Some(id)));
        }
        if tracked.lifecycle.stage() == InvocationStage::Created
            || tracked.lifecycle.stage() == InvocationStage::Queued
        {
            return Err(RuntimeFrameError::InvalidTransition);
        }
        let disposition = tracked
            .lifecycle
            .finish(outcome.clone())
            .map_err(|_| RuntimeFrameError::InvalidTransition)?;
        Ok(InvocationUpdate::Terminal {
            invocation_id: id,
            outcome,
            disposition,
        })
    }
}

fn diagnostic(
    kind: RuntimeDiagnosticKind,
    invocation_id: Option<InvocationId>,
) -> InvocationUpdate {
    InvocationUpdate::Diagnostic(RuntimeDiagnostic {
        kind,
        invocation_id,
    })
}

fn invocation_id(value: Option<wire::Id>) -> Result<InvocationId, RuntimeFrameError> {
    let value = value.ok_or(RuntimeFrameError::InvalidTransition)?;
    InvocationId::new(value.value).map_err(|_| RuntimeFrameError::InvalidTransition)
}

#[cfg(test)]
mod tests {
    use router_protocol::v1 as wire;
    use wire::server_frame;

    use super::{
        ConnectRuntime, ConnectRuntimeUpdate, InvocationOutputMode, InvocationUpdate,
        RuntimeDiagnosticKind, RuntimeFrameError,
    };
    use crate::{
        ConnectAdmission, DescriptorPolicy, InvocationId, ProtocolVersionRange, TerminalDisposition,
    };

    const SCHEMA: &[u8] = br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"name":{"type":"string"}},"required":["name"],"additionalProperties":false}"#;

    fn ack() -> wire::HandshakeAck {
        let compiled = router_json_schema::CompiledSchema::compile(
            "profile",
            SCHEMA,
            &router_json_schema::Limits::default(),
        )
        .unwrap();
        let schema = || wire::SchemaDocument {
            utf8_json: SCHEMA.to_vec(),
            schema_id: "profile".to_owned(),
            schema_profile: router_json_schema::PROFILE_ID.to_owned(),
            canonical_schema_digest: Some(wire::Digest {
                algorithm: "sha-256".to_owned(),
                value: compiled.digest.to_vec(),
            }),
        };
        wire::HandshakeAck {
            selected_protocol: Some(wire::ProtocolVersion { major: 1, minor: 0 }),
            descriptor: Some(wire::CapabilityDescriptor {
                module_id: "module-a".to_owned(),
                implementation_name: "test".to_owned(),
                implementation_version: "1".to_owned(),
                capabilities: vec![wire::Capability {
                    capability_id: "lookup".to_owned(),
                    semantic_version: "1.0".to_owned(),
                }],
                operations: vec![wire::OperationDescriptor {
                    operation_id: "lookup".to_owned(),
                    semantic_version: "1.0".to_owned(),
                    input_schema: Some(schema()),
                    output_schema: Some(schema()),
                    output_modes: vec!["events".to_owned()],
                    idempotent: false,
                    supports_cancel: true,
                    max_concurrency: 1,
                    media: vec![],
                }],
                extensions: vec![],
                max_concurrency: 1,
            }),
            generation_id: Some(wire::Id {
                value: "generation-1".to_owned(),
            }),
            selected_extensions: vec![],
        }
    }

    fn runtime() -> ConnectRuntime {
        let policy = DescriptorPolicy {
            configured_module_id: "module-a".to_owned(),
            allowed_capabilities: ["lookup".to_owned()].into_iter().collect(),
            required_capabilities: ["lookup".to_owned()].into_iter().collect(),
            supported_extensions: Default::default(),
            required_extensions: Default::default(),
        };
        ConnectRuntime::new(ConnectAdmission::new(
            ProtocolVersionRange {
                major: 1,
                min_minor: 0,
                max_minor: 1,
            },
            policy,
            router_json_schema::Limits::default(),
        ))
    }

    fn server(body: server_frame::Body, message_id: &str) -> wire::ServerFrame {
        wire::ServerFrame {
            protocol: Some(wire::ProtocolVersion { major: 1, minor: 0 }),
            connection_generation: Some(wire::Id {
                value: "generation-1".to_owned(),
            }),
            message_id: Some(wire::Id {
                value: message_id.to_owned(),
            }),
            body: Some(body),
        }
    }

    fn make_ready(runtime: &mut ConnectRuntime) {
        assert_eq!(
            runtime.process_server_frame(server(server_frame::Body::HandshakeAck(ack()), "ack")),
            Ok(ConnectRuntimeUpdate::HandshakeProgress { ready: false })
        );
        assert_eq!(
            runtime.process_server_frame(server(
                server_frame::Body::Ready(wire::Ready {
                    generation_id: Some(wire::Id {
                        value: "generation-1".to_owned()
                    }),
                }),
                "ready"
            )),
            Ok(ConnectRuntimeUpdate::HandshakeProgress { ready: true })
        );
    }

    fn json_payload(valid: bool) -> wire::JsonPayload {
        let compiled = router_json_schema::CompiledSchema::compile(
            "profile",
            SCHEMA,
            &router_json_schema::Limits::default(),
        )
        .unwrap();
        wire::JsonPayload {
            utf8_json: if valid {
                br#"{"name":"Ada"}"#.to_vec()
            } else {
                br#"{"wrong":true}"#.to_vec()
            },
            schema_id: "profile".to_owned(),
            schema_profile: router_json_schema::PROFILE_ID.to_owned(),
            schema_digest: Some(wire::Digest {
                algorithm: "sha-256".to_owned(),
                value: compiled.digest.to_vec(),
            }),
        }
    }

    fn event(sequence: u64, valid_payload: bool) -> server_frame::Body {
        server_frame::Body::OperationEvent(wire::OperationEvent {
            invocation_id: Some(wire::Id {
                value: "inv-1".to_owned(),
            }),
            sequence,
            event_kind: "update".to_owned(),
            payload: Some(json_payload(valid_payload)),
            data: vec![],
        })
    }

    #[test]
    fn handshake_dispatch_and_ordered_stream_events_are_correlated() {
        let mut handler = runtime();
        make_ready(&mut handler);
        let id = InvocationId::new("inv-1").unwrap();
        handler
            .register_dispatched_invocation(id.clone(), "lookup", InvocationOutputMode::Events)
            .unwrap();
        for (sequence, message_id) in [(10, "event-1"), (11, "event-2")] {
            assert!(matches!(
                handler.process_server_frame(server(event(sequence, true), message_id)),
                Ok(ConnectRuntimeUpdate::Invocation(InvocationUpdate::OperationEvent {
                    invocation_id,
                    sequence: actual,
                    ..
                })) if invocation_id == id && actual == sequence
            ));
        }
        assert!(handler.admission().is_ready());
    }

    #[test]
    fn unknown_invocation_is_diagnostic_and_keeps_generation_ready() {
        let mut unknown_runtime = runtime();
        make_ready(&mut unknown_runtime);
        assert_eq!(
            unknown_runtime.process_server_frame(server(event(1, true), "unknown")),
            Ok(ConnectRuntimeUpdate::Invocation(
                InvocationUpdate::Diagnostic(super::RuntimeDiagnostic {
                    kind: RuntimeDiagnosticKind::UnknownInvocation,
                    invocation_id: Some(InvocationId::new("inv-1").unwrap()),
                })
            ))
        );
        assert!(unknown_runtime.admission().is_ready());

        let mut runtime = runtime();
        make_ready(&mut runtime);
        runtime
            .register_dispatched_invocation(
                InvocationId::new("inv-1").unwrap(),
                "lookup",
                InvocationOutputMode::Events,
            )
            .unwrap();
        assert!(matches!(
            runtime.process_server_frame(server(event(1, false), "bad-payload")),
            Err(RuntimeFrameError::InvalidPayload(_))
        ));
        assert!(!runtime.admission().is_ready());
    }

    fn accepted(id: &str) -> server_frame::Body {
        server_frame::Body::Accepted(wire::Accepted {
            invocation_id: Some(wire::Id {
                value: id.to_owned(),
            }),
        })
    }

    fn started(id: &str) -> server_frame::Body {
        server_frame::Body::Started(wire::Started {
            invocation_id: Some(wire::Id {
                value: id.to_owned(),
            }),
        })
    }

    #[test]
    fn unknown_and_duplicate_progress_are_diagnostic_without_state_change() {
        let mut runtime = runtime();
        make_ready(&mut runtime);
        let id = InvocationId::new("inv-1").unwrap();
        runtime
            .register_dispatched_invocation(id.clone(), "lookup", InvocationOutputMode::Events)
            .unwrap();

        assert!(matches!(
            runtime.process_server_frame(server(accepted("missing"), "a-0")),
            Ok(ConnectRuntimeUpdate::Invocation(InvocationUpdate::Diagnostic(
                super::RuntimeDiagnostic {
                    kind: RuntimeDiagnosticKind::UnknownInvocation,
                    invocation_id: Some(actual_id),
                }
            ))) if actual_id.as_str() == "missing"
        ));
        assert_eq!(
            runtime.process_server_frame(server(accepted("inv-1"), "a-1")),
            Ok(ConnectRuntimeUpdate::Invocation(
                InvocationUpdate::Accepted(id.clone())
            ))
        );
        assert!(matches!(
            runtime.process_server_frame(server(accepted("inv-1"), "a-2")),
            Ok(ConnectRuntimeUpdate::Invocation(
                InvocationUpdate::Diagnostic(super::RuntimeDiagnostic {
                    kind: RuntimeDiagnosticKind::DuplicateAccepted,
                    ..
                })
            ))
        ));
        assert_eq!(
            runtime.process_server_frame(server(started("inv-1"), "s-0")),
            Ok(ConnectRuntimeUpdate::Invocation(InvocationUpdate::Started(
                id.clone()
            )))
        );
        for (frame, kind, message_id) in [
            (
                accepted("inv-1"),
                RuntimeDiagnosticKind::DuplicateAccepted,
                "a-3",
            ),
            (
                started("inv-1"),
                RuntimeDiagnosticKind::DuplicateStarted,
                "s-1",
            ),
        ] {
            assert!(matches!(
                runtime.process_server_frame(server(frame, message_id)),
                Ok(ConnectRuntimeUpdate::Invocation(InvocationUpdate::Diagnostic(
                    super::RuntimeDiagnostic { kind: actual, invocation_id: Some(actual_id) }
                ))) if actual == kind && actual_id == id
            ));
        }
        assert!(runtime.admission().is_ready());
    }

    #[test]
    fn duplicate_or_non_increasing_sequence_closes_generation() {
        let mut runtime = runtime();
        make_ready(&mut runtime);
        runtime
            .register_dispatched_invocation(
                InvocationId::new("inv-1").unwrap(),
                "lookup",
                InvocationOutputMode::Events,
            )
            .unwrap();
        let _ = runtime
            .process_server_frame(server(event(4, true), "event-1"))
            .unwrap();
        assert_eq!(
            runtime.process_server_frame(server(event(4, true), "event-duplicate")),
            Err(RuntimeFrameError::InvalidEventSequence)
        );
        assert!(!runtime.admission().is_ready());
    }

    #[test]
    fn terminal_is_validated_and_first_outcome_is_immutable() {
        let mut runtime = runtime();
        make_ready(&mut runtime);
        let id = InvocationId::new("inv-1").unwrap();
        runtime
            .register_dispatched_invocation(id.clone(), "lookup", InvocationOutputMode::Events)
            .unwrap();
        let _ = runtime
            .process_server_frame(server(event(1, true), "event-1"))
            .unwrap();
        let terminal = || {
            server_frame::Body::Terminal(wire::Terminal {
                invocation_id: Some(wire::Id {
                    value: "inv-1".to_owned(),
                }),
                outcome: Some(wire::TerminalOutcome {
                    outcome: wire::OutcomeKind::Succeeded as i32,
                    cause: wire::CauseCategory::CauseUnspecified as i32,
                    execution: wire::ExecutionKnowledge::Completed as i32,
                    result: None,
                    safe_message: String::new(),
                    diagnostic_id: String::new(),
                    retry_hint: false,
                    target_code_namespace: String::new(),
                    target_code: String::new(),
                }),
            })
        };
        assert!(matches!(
            runtime.process_server_frame(server(terminal(), "terminal-1")),
            Ok(ConnectRuntimeUpdate::Invocation(
                InvocationUpdate::Terminal {
                    disposition: TerminalDisposition::Applied,
                    ..
                }
            ))
        ));
        assert_eq!(
            runtime.process_server_frame(server(terminal(), "terminal-2")),
            Ok(ConnectRuntimeUpdate::Invocation(
                InvocationUpdate::Diagnostic(super::RuntimeDiagnostic {
                    kind: RuntimeDiagnosticKind::DuplicateTerminal,
                    invocation_id: Some(id.clone()),
                })
            ))
        );
        let mut conflicting = terminal();
        if let server_frame::Body::Terminal(frame) = &mut conflicting {
            frame.outcome.as_mut().unwrap().safe_message = "conflicting result".to_owned();
        }
        assert_eq!(
            runtime.process_server_frame(server(conflicting, "terminal-conflict")),
            Ok(ConnectRuntimeUpdate::Invocation(
                InvocationUpdate::Diagnostic(super::RuntimeDiagnostic {
                    kind: RuntimeDiagnosticKind::ConflictingLateTerminal,
                    invocation_id: Some(id.clone()),
                })
            ))
        );
        assert_eq!(
            runtime.process_server_frame(server(event(2, true), "event-late")),
            Ok(ConnectRuntimeUpdate::Invocation(
                InvocationUpdate::Diagnostic(super::RuntimeDiagnostic {
                    kind: RuntimeDiagnosticKind::EventAfterTerminal,
                    invocation_id: Some(id.clone()),
                })
            ))
        );
        assert!(matches!(
            runtime.process_server_frame(server(accepted("inv-1"), "accepted-late")),
            Ok(ConnectRuntimeUpdate::Invocation(InvocationUpdate::Diagnostic(
                super::RuntimeDiagnostic {
                    kind: RuntimeDiagnosticKind::DuplicateAccepted,
                    invocation_id: Some(actual_id),
                }
            ))) if actual_id == id
        ));
        assert!(matches!(
            runtime.process_server_frame(server(started("inv-1"), "started-late")),
            Ok(ConnectRuntimeUpdate::Invocation(InvocationUpdate::Diagnostic(
                super::RuntimeDiagnostic {
                    kind: RuntimeDiagnosticKind::DuplicateStarted,
                    invocation_id: Some(actual_id),
                }
            ))) if actual_id == id
        ));
        assert!(runtime.admission().is_ready());
    }
}
