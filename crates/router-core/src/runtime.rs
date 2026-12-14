use std::collections::HashMap;
use std::fmt;

use prost::Message;
use router_protocol::v1 as wire;
use router_protocol::v1::server_frame::Body;

use crate::{
    ConnectAdmission, ConnectAdmissionError, InvocationId, InvocationLifecycle, InvocationStage,
    JsonPayload, PayloadRole, TerminalDisposition, TerminalOutcome,
};

const DEFAULT_INLINE_DATA_BYTES: u64 = 256 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvocationOutputMode {
    Unary,
    Events,
    Items,
}

impl InvocationOutputMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unary => "unary",
            Self::Events => "events",
            Self::Items => "items",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuntimeFrameError {
    Admission(ConnectAdmissionError),
    UnexpectedFrameBody,
    UnknownInvocation,
    InvalidInvocationId,
    DuplicateInvocation,
    OperationNotAdmitted,
    OutputModeMismatch,
    UnsupportedOutputMode,
    InvalidTransition,
    InvalidTerminalSemantics,
    UnsupportedRuntimeFrame,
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
            Self::InvalidInvocationId => {
                formatter.write_str("runtime server frame has a missing or invalid invocation ID")
            }
            Self::DuplicateInvocation => {
                formatter.write_str("invocation ID is already registered on this generation")
            }
            Self::OperationNotAdmitted => formatter.write_str("operation is not admitted"),
            Self::OutputModeMismatch => {
                formatter.write_str("output mode does not match the admitted operation")
            }
            Self::UnsupportedOutputMode => {
                formatter.write_str("output mode has no runtime mapping")
            }
            Self::InvalidTransition => {
                formatter.write_str("runtime server frame is invalid for the invocation state")
            }
            Self::InvalidTerminalSemantics => {
                formatter.write_str("terminal outcome is invalid for this invocation")
            }
            Self::UnsupportedRuntimeFrame => formatter
                .write_str("runtime server frame body is not implemented by this processor"),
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
    EventBuffered {
        invocation_id: InvocationId,
        sequence: u64,
    },
    LifecycleAction {
        invocation_id: InvocationId,
        action: crate::InvocationAction,
    },
    OperationEvent {
        invocation_id: InvocationId,
        sequence: u64,
        event_kind: String,
        payload: Option<JsonPayload>,
        data: Vec<wire::DataPart>,
    },
    OperationItem {
        invocation_id: InvocationId,
        sequence: u64,
        payload: JsonPayload,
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
    runtime_id: Option<crate::RuntimeId>,
    output_mode: InvocationOutputMode,
    lifecycle: InvocationLifecycle,
    stream_buffer: crate::BoundedEventBuffer<InvocationUpdate>,
}

#[derive(Clone, Debug)]
pub struct ConnectRuntime {
    admission: ConnectAdmission,
    invocations: HashMap<InvocationId, TrackedInvocation>,
    stream_buffer_events: usize,
    stream_buffer_bytes: usize,
    max_inline_data_bytes: u64,
}

impl ConnectRuntime {
    pub fn new(admission: ConnectAdmission) -> Self {
        Self {
            admission,
            invocations: HashMap::new(),
            stream_buffer_events: crate::DEFAULT_STREAM_BUFFER_EVENTS,
            stream_buffer_bytes: crate::DEFAULT_STREAM_BUFFER_BYTES,
            max_inline_data_bytes: DEFAULT_INLINE_DATA_BYTES,
        }
    }

    pub fn with_stream_buffer_limits(
        admission: ConnectAdmission,
        max_events_per_invocation: usize,
        max_bytes_per_invocation: usize,
    ) -> Result<Self, crate::StreamBufferError> {
        crate::BoundedEventBuffer::<()>::new(max_events_per_invocation, max_bytes_per_invocation)?;
        Ok(Self {
            admission,
            invocations: HashMap::new(),
            stream_buffer_events: max_events_per_invocation,
            stream_buffer_bytes: max_bytes_per_invocation,
            max_inline_data_bytes: DEFAULT_INLINE_DATA_BYTES,
        })
    }

    pub fn with_inline_data_limit(mut self, max_bytes: u64) -> Self {
        self.max_inline_data_bytes = max_bytes;
        self
    }

    pub fn admission(&self) -> &ConnectAdmission {
        &self.admission
    }

    pub fn admission_mut(&mut self) -> &mut ConnectAdmission {
        &mut self.admission
    }

    /// Pop the next accepted progress event or item, including after terminal.
    /// Consumers must deliver this prefix before publishing the terminal.
    pub fn pop_buffered_event(&mut self, invocation_id: &InvocationId) -> Option<InvocationUpdate> {
        let tracked = self.invocations.get_mut(invocation_id)?;
        tracked.stream_buffer.pop().map(|event| event.value)
    }

    pub fn buffered_event_count(&self, invocation_id: &InvocationId) -> Option<usize> {
        self.invocations
            .get(invocation_id)
            .map(|tracked| tracked.stream_buffer.len())
    }

    pub fn buffered_event_bytes(&self, invocation_id: &InvocationId) -> Option<usize> {
        self.invocations
            .get(invocation_id)
            .map(|tracked| tracked.stream_buffer.buffered_bytes())
    }

    pub fn stream_buffer_limits(&self) -> (usize, usize) {
        (self.stream_buffer_events, self.stream_buffer_bytes)
    }

    pub fn invocation_lifecycle(
        &self,
        invocation_id: &InvocationId,
    ) -> Option<&InvocationLifecycle> {
        self.invocations
            .get(invocation_id)
            .map(|tracked| &tracked.lifecycle)
    }

    pub fn invocation_operation(&self, invocation_id: &InvocationId) -> Option<&str> {
        self.invocations
            .get(invocation_id)
            .map(|tracked| tracked.operation_id.as_str())
    }

    pub fn invocation_runtime(&self, invocation_id: &InvocationId) -> Option<&crate::RuntimeId> {
        self.invocations.get(invocation_id)?.runtime_id.as_ref()
    }

    /// Remove runtime authority from a previously dispatched invocation.
    pub fn revoke_invocation_runtime(
        &mut self,
        invocation_id: &InvocationId,
        runtime_id: &crate::RuntimeId,
    ) {
        if let Some(tracked) = self.invocations.get_mut(invocation_id) {
            if tracked.runtime_id.as_ref() == Some(runtime_id) {
                tracked.runtime_id = None;
            }
        }
    }

    /// Remove a uniquely named call after terminal or once its connection is
    /// being closed. Returns the first terminal, if Core accepted one. The
    /// caller must never reuse this ID; late frames are then unknown calls.
    pub fn retire_invocation(&mut self, id: &InvocationId) -> Option<TerminalOutcome> {
        self.invocations.remove(id)?.lifecycle.terminal().cloned()
    }

    pub fn observe_invocation_deadline(
        &mut self,
        invocation_id: &InvocationId,
        now: std::time::Instant,
    ) -> Result<InvocationUpdate, RuntimeFrameError> {
        self.apply_lifecycle_action(invocation_id, |lifecycle| lifecycle.observe_deadline(now))
    }

    pub fn request_invocation_cancel(
        &mut self,
        invocation_id: &InvocationId,
        now: std::time::Instant,
    ) -> Result<InvocationUpdate, RuntimeFrameError> {
        self.apply_lifecycle_action(invocation_id, |lifecycle| lifecycle.request_cancel(now))
    }

    pub fn observe_invocation_cancel_grace(
        &mut self,
        invocation_id: &InvocationId,
        now: std::time::Instant,
    ) -> Result<InvocationUpdate, RuntimeFrameError> {
        self.apply_lifecycle_action(invocation_id, |lifecycle| {
            lifecycle.observe_cancel_grace(now)
        })
    }

    fn apply_lifecycle_action(
        &mut self,
        invocation_id: &InvocationId,
        transition: impl FnOnce(
            &mut InvocationLifecycle,
        )
            -> Result<crate::InvocationAction, crate::InvocationTransitionError>,
    ) -> Result<InvocationUpdate, RuntimeFrameError> {
        let tracked = self
            .invocations
            .get_mut(invocation_id)
            .ok_or(RuntimeFrameError::UnknownInvocation)?;
        let action =
            transition(&mut tracked.lifecycle).map_err(|_| RuntimeFrameError::InvalidTransition)?;
        let update = if action == crate::InvocationAction::TerminalApplied {
            let outcome = tracked
                .lifecycle
                .terminal()
                .cloned()
                .ok_or(RuntimeFrameError::InvalidTransition)?;
            InvocationUpdate::Terminal {
                invocation_id: invocation_id.clone(),
                outcome,
                disposition: TerminalDisposition::Applied,
            }
        } else {
            InvocationUpdate::LifecycleAction {
                invocation_id: invocation_id.clone(),
                action,
            }
        };
        Ok(update)
    }

    pub fn fail_active_invocations_transport_lost(&mut self) -> Vec<InvocationUpdate> {
        let mut updates = Vec::new();
        for (invocation_id, tracked) in &mut self.invocations {
            if tracked.lifecycle.terminal().is_some()
                || !matches!(
                    tracked.lifecycle.stage(),
                    InvocationStage::Dispatched
                        | InvocationStage::Accepted
                        | InvocationStage::Running
                )
            {
                continue;
            }
            let outcome = TerminalOutcome {
                outcome: crate::OutcomeKind::Unknown,
                cause: Some(crate::CauseCategory::TransportLost),
                execution: crate::ExecutionKnowledge::PossiblyStarted,
                result: None,
                safe_message: None,
                diagnostic_id: None,
                retry_hint: false,
                target_code_namespace: None,
                target_code: None,
            };
            if tracked.lifecycle.finish(outcome.clone()).is_ok() {
                updates.push(InvocationUpdate::Terminal {
                    invocation_id: invocation_id.clone(),
                    outcome,
                    disposition: TerminalDisposition::Applied,
                });
            }
        }
        self.admission.fail();
        updates
    }

    pub fn fail_invocation_stream_overflow(
        &mut self,
        invocation_id: &InvocationId,
    ) -> Result<InvocationUpdate, RuntimeFrameError> {
        let tracked = self
            .invocations
            .get_mut(invocation_id)
            .ok_or(RuntimeFrameError::UnknownInvocation)?;
        if tracked.lifecycle.terminal().is_some() {
            return Ok(diagnostic(
                RuntimeDiagnosticKind::EventAfterTerminal,
                Some(invocation_id.clone()),
            ));
        }
        if !matches!(
            tracked.lifecycle.stage(),
            InvocationStage::Dispatched | InvocationStage::Accepted | InvocationStage::Running
        ) {
            return Err(RuntimeFrameError::InvalidTransition);
        }
        apply_resource_exhausted(invocation_id, tracked)
    }

    pub fn register_dispatched_invocation(
        &mut self,
        invocation_id: InvocationId,
        operation_id: impl Into<String>,
        output_mode: InvocationOutputMode,
    ) -> Result<(), RuntimeFrameError> {
        self.register_dispatched_invocation_with_timing(
            invocation_id,
            operation_id,
            output_mode,
            crate::InvocationTiming::new(None, crate::DEFAULT_CANCELLATION_GRACE),
        )
    }

    pub fn register_dispatched_invocation_with_timing(
        &mut self,
        invocation_id: InvocationId,
        operation_id: impl Into<String>,
        output_mode: InvocationOutputMode,
        timing: crate::InvocationTiming,
    ) -> Result<(), RuntimeFrameError> {
        self.register_dispatched_invocation_with_runtime(
            invocation_id,
            operation_id,
            output_mode,
            timing,
            None,
        )
    }

    pub fn register_dispatched_invocation_with_runtime(
        &mut self,
        invocation_id: InvocationId,
        operation_id: impl Into<String>,
        output_mode: InvocationOutputMode,
        timing: crate::InvocationTiming,
        runtime_id: Option<crate::RuntimeId>,
    ) -> Result<(), RuntimeFrameError> {
        if !self.admission.is_ready() {
            return Err(RuntimeFrameError::InvalidTransition);
        }
        if self.invocations.contains_key(&invocation_id) {
            return Err(RuntimeFrameError::DuplicateInvocation);
        }
        let operation_id = operation_id.into();
        let operation = self
            .admission
            .ready_generation()
            .and_then(|generation| generation.operation(&operation_id))
            .ok_or(RuntimeFrameError::OperationNotAdmitted)?;
        if operation.output_mode != output_mode.as_str() {
            return Err(RuntimeFrameError::OutputModeMismatch);
        }
        let mut lifecycle = InvocationLifecycle::with_timing(timing);
        lifecycle
            .queue()
            .and_then(|()| lifecycle.dispatch())
            .map_err(|_| RuntimeFrameError::InvalidTransition)?;
        self.invocations.insert(
            invocation_id,
            TrackedInvocation {
                operation_id,
                runtime_id,
                output_mode,
                lifecycle,
                stream_buffer: crate::BoundedEventBuffer::new(
                    self.stream_buffer_events,
                    self.stream_buffer_bytes,
                )
                .expect("nonzero protocol stream buffer defaults"),
            },
        );
        Ok(())
    }

    pub fn process_server_frame(
        &mut self,
        frame: wire::ServerFrame,
    ) -> Result<ConnectRuntimeUpdate, RuntimeFrameError> {
        self.process_server_frame_with_references(frame, std::time::Instant::now(), |_, _, _| false)
    }

    /// The owning transport may attest each reference against its completed data
    /// plane. Core still validates the reference's shape and operation capability.
    pub fn process_server_frame_with_references(
        &mut self,
        frame: wire::ServerFrame,
        now: std::time::Instant,
        verify_reference: impl Fn(&InvocationId, &crate::RuntimeId, &wire::DataPart) -> bool,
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
        let frame_charge = frame.encoded_len();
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
                .operation_event(value, frame_charge, now, verify_reference)
                .map(ConnectRuntimeUpdate::Invocation),
            Body::OperationItem(value) => self
                .operation_item(value, frame_charge)
                .map(ConnectRuntimeUpdate::Invocation),
            Body::Terminal(value) => self.terminal(value).map(ConnectRuntimeUpdate::Invocation),
            Body::HandshakeAck(_) | Body::Ready(_) => Err(RuntimeFrameError::UnexpectedFrameBody),
            _ => Err(RuntimeFrameError::UnsupportedRuntimeFrame),
        };
        if let Err(error) = &result {
            if !matches!(error, RuntimeFrameError::InvalidTerminalSemantics) {
                self.admission.fail();
            }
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
        charged_bytes: usize,
        now: std::time::Instant,
        verify_reference: impl Fn(&InvocationId, &crate::RuntimeId, &wire::DataPart) -> bool,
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
        if tracked.output_mode != InvocationOutputMode::Events {
            return fail_invocation_protocol(&id, tracked);
        }
        if value.event_kind.is_empty() || (value.payload.is_none() && value.data.is_empty()) {
            return fail_invocation_protocol(&id, tracked);
        }
        if !matches!(
            tracked.lifecycle.stage(),
            InvocationStage::Dispatched | InvocationStage::Accepted | InvocationStage::Running
        ) {
            return Err(RuntimeFrameError::InvalidTransition);
        }
        if !value.data.is_empty() {
            let admitted = self
                .admission
                .ready_generation()
                .ok_or(RuntimeFrameError::InvalidTransition)?;
            let capabilities = admitted.operation_media(&tracked.operation_id);
            for part in &value.data {
                if part.transfer_id.is_some() {
                    if !part.inline_data.is_empty()
                        || part.media_kind.is_empty()
                        || part.media_type.is_empty()
                        || part.encoding.is_empty()
                        || !capabilities.iter().any(|cap| {
                            cap.supports_transfer
                                && cap.extension_profile == "transfer-result"
                                && cap.media_kind == part.media_kind
                                && cap.media_types.contains(&part.media_type)
                                && cap.encodings.contains(&part.encoding)
                        })
                        || tracked.lifecycle.cancellation_request().is_some()
                        || tracked
                            .lifecycle
                            .timing()
                            .is_some_and(|timing| timing.is_expired(now))
                        || !tracked
                            .runtime_id
                            .as_ref()
                            .is_some_and(|runtime| verify_reference(&id, runtime, part))
                    {
                        return fail_invocation_protocol(&id, tracked);
                    }
                    continue;
                }
                if let Err(cause) =
                    validate_inline_part(part, capabilities, self.max_inline_data_bytes)
                {
                    return fail_invocation_with_cause(&id, tracked, cause);
                }
            }
        }
        let payload = value.payload.as_ref().map(JsonPayload::from);
        if let Some(payload) = &payload {
            let admitted = self
                .admission
                .admitted_generation()
                .ok_or(RuntimeFrameError::InvalidTransition)?;
            let role = PayloadRole::Event;
            if let Err(error) =
                admitted
                    .schemas()
                    .validate_payload(&tracked.operation_id, role, payload)
            {
                return fail_invocation_with_cause(&id, tracked, error.cause(role));
            }
        }
        let update = InvocationUpdate::OperationEvent {
            invocation_id: id.clone(),
            sequence: value.sequence,
            event_kind: value.event_kind,
            payload,
            data: value.data,
        };
        buffer_stream_update(id, tracked, value.sequence, charged_bytes, update)
    }

    fn operation_item(
        &mut self,
        value: wire::OperationItem,
        charged_bytes: usize,
    ) -> Result<InvocationUpdate, RuntimeFrameError> {
        let id = invocation_id(value.invocation_id)?;
        let Some(tracked) = self.invocations.get_mut(&id) else {
            return Ok(diagnostic(
                RuntimeDiagnosticKind::UnknownInvocation,
                Some(id),
            ));
        };
        if tracked.lifecycle.terminal().is_some() {
            return Ok(diagnostic(
                RuntimeDiagnosticKind::EventAfterTerminal,
                Some(id),
            ));
        }
        if tracked.output_mode != InvocationOutputMode::Items {
            return fail_invocation_protocol(&id, tracked);
        }
        let Some(payload) = value.payload.as_ref().map(JsonPayload::from) else {
            return fail_invocation_protocol(&id, tracked);
        };
        let admitted = self
            .admission
            .admitted_generation()
            .ok_or(RuntimeFrameError::InvalidTransition)?;
        let role = PayloadRole::Item;
        if let Err(error) =
            admitted
                .schemas()
                .validate_payload(&tracked.operation_id, role, &payload)
        {
            return fail_invocation_with_cause(&id, tracked, error.cause(role));
        }
        let update = InvocationUpdate::OperationItem {
            invocation_id: id.clone(),
            sequence: value.sequence,
            payload,
        };
        buffer_stream_update(id, tracked, value.sequence, charged_bytes, update)
    }

    fn terminal(&mut self, value: wire::Terminal) -> Result<InvocationUpdate, RuntimeFrameError> {
        let id = invocation_id(value.invocation_id)?;
        let Some(tracked) = self.invocations.get_mut(&id) else {
            return Ok(diagnostic(
                RuntimeDiagnosticKind::UnknownInvocation,
                Some(id),
            ));
        };
        let previous_terminal = tracked.lifecycle.terminal();
        let cancel_negotiated = self
            .admission
            .ready_generation()
            .is_some_and(crate::AdmittedGeneration::route_cancel_negotiated);
        let outcome = match value
            .outcome
            .as_ref()
            .filter(|outcome| {
                cancel_negotiated || outcome.cause != wire::CauseCategory::CancelledCause as i32
            })
            .and_then(|outcome| TerminalOutcome::try_from(outcome).ok())
        {
            Some(outcome) => outcome,
            None if previous_terminal.is_some() => {
                return Ok(diagnostic(
                    RuntimeDiagnosticKind::ConflictingLateTerminal,
                    Some(id),
                ));
            }
            None => return Err(RuntimeFrameError::InvalidTerminalSemantics),
        };
        if let Some(previous) = previous_terminal {
            let kind = if previous == &outcome {
                RuntimeDiagnosticKind::DuplicateTerminal
            } else {
                RuntimeDiagnosticKind::ConflictingLateTerminal
            };
            return Ok(diagnostic(kind, Some(id)));
        }
        if tracked.output_mode == InvocationOutputMode::Items
            && outcome.outcome == crate::OutcomeKind::Succeeded
            && outcome.result.is_none()
        {
            return fail_invocation_protocol(&id, tracked);
        }
        if let Some(payload) = &outcome.result {
            let admitted = self
                .admission
                .admitted_generation()
                .ok_or(RuntimeFrameError::InvalidTransition)?;
            if let Err(error) = admitted.schemas().validate_payload(
                &tracked.operation_id,
                PayloadRole::Output,
                payload,
            ) {
                return fail_invocation_with_cause(&id, tracked, error.cause(PayloadRole::Output));
            }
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

fn buffer_stream_update(
    id: InvocationId,
    tracked: &mut TrackedInvocation,
    sequence: u64,
    charged_bytes: usize,
    update: InvocationUpdate,
) -> Result<InvocationUpdate, RuntimeFrameError> {
    match tracked.lifecycle.accept_stream_event(
        &mut tracked.stream_buffer,
        sequence,
        charged_bytes,
        update,
    ) {
        Ok(()) => {}
        Err(crate::StreamBufferError::InvalidSequence) => {
            return fail_invocation_protocol(&id, tracked);
        }
        Err(crate::StreamBufferError::Full | crate::StreamBufferError::EventTooLarge) => {
            return apply_resource_exhausted(&id, tracked);
        }
        Err(_) => return Err(RuntimeFrameError::InvalidTransition),
    }
    if tracked.lifecycle.stage() != InvocationStage::Running {
        tracked
            .lifecycle
            .start()
            .map_err(|_| RuntimeFrameError::InvalidTransition)?;
    }
    Ok(InvocationUpdate::EventBuffered {
        invocation_id: id,
        sequence,
    })
}

fn validate_inline_part(
    part: &wire::DataPart,
    capabilities: &[wire::MediaCapability],
    max_inline_data_bytes: u64,
) -> Result<(), crate::CauseCategory> {
    use crate::CauseCategory::{ProtocolError, ResourceExhausted};

    // Only the explicit, nonempty inline representation is supported here.
    if part.inline_data.is_empty()
        || part.transfer_id.is_some()
        || part.media_kind.is_empty()
        || part.media_type.is_empty()
        || part.encoding.is_empty()
    {
        return Err(ProtocolError);
    }
    // Match fields on the same declaration, without assigning meanings to wire literals.
    let advertised_limit = capabilities
        .iter()
        .filter(|capability| {
            capability.media_kind == part.media_kind
                && capability.media_types.contains(&part.media_type)
                && capability.encodings.contains(&part.encoding)
                && capability.extension_profile.is_empty()
                && capability.max_inline_bytes > 0
        })
        .map(|capability| capability.max_inline_bytes)
        .max()
        .ok_or(ProtocolError)?;
    if part.inline_data.len() as u64 > advertised_limit.min(max_inline_data_bytes) {
        return Err(ResourceExhausted);
    }
    Ok(())
}

fn fail_invocation_protocol(
    invocation_id: &InvocationId,
    tracked: &mut TrackedInvocation,
) -> Result<InvocationUpdate, RuntimeFrameError> {
    fail_invocation_with_cause(invocation_id, tracked, crate::CauseCategory::ProtocolError)
}

fn fail_invocation_with_cause(
    invocation_id: &InvocationId,
    tracked: &mut TrackedInvocation,
    cause: crate::CauseCategory,
) -> Result<InvocationUpdate, RuntimeFrameError> {
    if tracked.lifecycle.terminal().is_some() {
        return Ok(diagnostic(
            RuntimeDiagnosticKind::EventAfterTerminal,
            Some(invocation_id.clone()),
        ));
    }
    let outcome = TerminalOutcome {
        outcome: crate::OutcomeKind::Failed,
        cause: Some(cause),
        execution: crate::ExecutionKnowledge::PossiblyStarted,
        result: None,
        safe_message: None,
        diagnostic_id: None,
        retry_hint: false,
        target_code_namespace: None,
        target_code: None,
    };
    tracked
        .lifecycle
        .finish(outcome.clone())
        .map_err(|_| RuntimeFrameError::InvalidTransition)?;
    Ok(InvocationUpdate::Terminal {
        invocation_id: invocation_id.clone(),
        outcome,
        disposition: TerminalDisposition::Applied,
    })
}

fn apply_resource_exhausted(
    invocation_id: &InvocationId,
    tracked: &mut TrackedInvocation,
) -> Result<InvocationUpdate, RuntimeFrameError> {
    let outcome = TerminalOutcome {
        outcome: crate::OutcomeKind::Failed,
        cause: Some(crate::CauseCategory::ResourceExhausted),
        execution: crate::ExecutionKnowledge::PossiblyStarted,
        result: None,
        safe_message: None,
        diagnostic_id: None,
        retry_hint: false,
        target_code_namespace: None,
        target_code: None,
    };
    tracked
        .lifecycle
        .finish(outcome.clone())
        .map_err(|_| RuntimeFrameError::InvalidTransition)?;
    Ok(InvocationUpdate::Terminal {
        invocation_id: invocation_id.clone(),
        outcome,
        disposition: TerminalDisposition::Applied,
    })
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
    let value = value.ok_or(RuntimeFrameError::InvalidInvocationId)?;
    InvocationId::new(value.value).map_err(|_| RuntimeFrameError::InvalidInvocationId)
}

#[cfg(test)]
mod tests {
    mod items;

    use prost::Message;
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
                    item_schema: None,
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
        make_ready_with_ack(runtime, ack());
    }

    fn make_ready_with_ack(runtime: &mut ConnectRuntime, ack: wire::HandshakeAck) {
        assert_eq!(
            runtime.process_server_frame(server(server_frame::Body::HandshakeAck(ack), "ack")),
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
                Ok(ConnectRuntimeUpdate::Invocation(InvocationUpdate::EventBuffered {
                    invocation_id,
                    sequence: actual,
                })) if invocation_id == id && actual == sequence
            ));
        }
        assert_eq!(handler.buffered_event_count(&id), Some(2));
        assert_eq!(
            handler.buffered_event_bytes(&id),
            Some(2 * server(event(10, true), "event-1").encoded_len())
        );
        assert!(matches!(
            handler.pop_buffered_event(&id),
            Some(InvocationUpdate::OperationEvent { sequence: 10, .. })
        ));
        assert_eq!(handler.buffered_event_count(&id), Some(1));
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
        let update = runtime
            .process_server_frame(server(event(1, false), "bad-payload"))
            .unwrap();
        assert!(matches!(
            update,
            ConnectRuntimeUpdate::Invocation(InvocationUpdate::Terminal {
                outcome: crate::TerminalOutcome {
                    outcome: crate::OutcomeKind::Failed,
                    cause: Some(crate::CauseCategory::ProtocolError),
                    execution: crate::ExecutionKnowledge::PossiblyStarted,
                    ..
                },
                disposition: TerminalDisposition::Applied,
                ..
            })
        ));
        assert!(runtime.admission().is_ready());
        assert_eq!(
            runtime.buffered_event_count(&InvocationId::new("inv-1").unwrap()),
            Some(0)
        );

        let mut malformed_runtime = ConnectRuntime::new(runtime.admission().clone());
        let malformed_id = InvocationId::new("inv-malformed").unwrap();
        malformed_runtime
            .register_dispatched_invocation(
                malformed_id.clone(),
                "lookup",
                InvocationOutputMode::Events,
            )
            .unwrap();
        let mut malformed = server_frame::Body::OperationEvent(wire::OperationEvent {
            invocation_id: Some(wire::Id {
                value: malformed_id.as_str().to_owned(),
            }),
            sequence: 1,
            event_kind: String::new(),
            payload: Some(json_payload(true)),
            data: vec![],
        });
        assert!(matches!(
            malformed_runtime.process_server_frame(server(malformed.clone(), "malformed-event")),
            Ok(ConnectRuntimeUpdate::Invocation(
                InvocationUpdate::Terminal {
                    outcome: crate::TerminalOutcome {
                        cause: Some(crate::CauseCategory::ProtocolError),
                        ..
                    },
                    ..
                }
            ))
        ));
        assert!(malformed_runtime.admission().is_ready());

        let mut unary_runtime = self::runtime();
        let mut unary_ack = ack();
        unary_ack.descriptor.as_mut().unwrap().operations[0].output_modes = vec!["unary".into()];
        make_ready_with_ack(&mut unary_runtime, unary_ack);
        let unary_id = InvocationId::new("inv-unary").unwrap();
        unary_runtime
            .register_dispatched_invocation(unary_id.clone(), "lookup", InvocationOutputMode::Unary)
            .unwrap();
        if let server_frame::Body::OperationEvent(event) = &mut malformed {
            event.invocation_id = Some(wire::Id {
                value: unary_id.as_str().to_owned(),
            });
        }
        assert!(matches!(
            unary_runtime.process_server_frame(server(malformed, "unexpected-event")),
            Ok(ConnectRuntimeUpdate::Invocation(
                InvocationUpdate::Terminal {
                    outcome: crate::TerminalOutcome {
                        cause: Some(crate::CauseCategory::ProtocolError),
                        ..
                    },
                    ..
                }
            ))
        ));
        assert!(unary_runtime.admission().is_ready());

        let mut bad_payload_runtime = ConnectRuntime::new(runtime.admission().clone());
        let bad_payload_id = InvocationId::new("inv-bad-payload").unwrap();
        bad_payload_runtime
            .register_dispatched_invocation(
                bad_payload_id.clone(),
                "lookup",
                InvocationOutputMode::Events,
            )
            .unwrap();
        let update = bad_payload_runtime
            .process_server_frame(server(
                server_frame::Body::OperationEvent(wire::OperationEvent {
                    invocation_id: Some(wire::Id {
                        value: bad_payload_id.as_str().to_owned(),
                    }),
                    sequence: 1,
                    event_kind: "update".to_owned(),
                    payload: Some(json_payload(false)),
                    data: vec![],
                }),
                "invalid-payload",
            ))
            .unwrap();
        assert!(matches!(
            update,
            ConnectRuntimeUpdate::Invocation(InvocationUpdate::Terminal {
                outcome: crate::TerminalOutcome {
                    cause: Some(crate::CauseCategory::ProtocolError),
                    ..
                },
                ..
            })
        ));
        assert!(bad_payload_runtime.admission().is_ready());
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
    fn runtime_stream_overflow_emits_resource_exhausted_and_keeps_generation_ready() {
        let mut base = runtime();
        make_ready(&mut base);
        let mut runtime =
            ConnectRuntime::with_stream_buffer_limits(base.admission().clone(), 2, 1).unwrap();
        let id = InvocationId::new("inv-1").unwrap();
        runtime
            .register_dispatched_invocation(id.clone(), "lookup", InvocationOutputMode::Events)
            .unwrap();
        let update = runtime
            .process_server_frame(server(event(1, true), "event-over-limit"))
            .unwrap();
        assert!(
            matches!(
                update,
                ConnectRuntimeUpdate::Invocation(InvocationUpdate::Terminal {
                    outcome: crate::TerminalOutcome {
                        outcome: crate::OutcomeKind::Failed,
                        cause: Some(crate::CauseCategory::ResourceExhausted),
                        execution: crate::ExecutionKnowledge::PossiblyStarted,
                        ..
                    },
                    disposition: TerminalDisposition::Applied,
                    ..
                })
            ),
            "unexpected overflow result: {update:?}"
        );
        assert_eq!(runtime.buffered_event_count(&id), Some(0));
        assert_eq!(runtime.buffered_event_bytes(&id), Some(0));
        assert!(runtime.admission().is_ready());
        assert_eq!(
            ConnectRuntime::with_stream_buffer_limits(base.admission().clone(), 0, 1).unwrap_err(),
            crate::StreamBufferError::ZeroLimit
        );
    }

    #[test]
    fn timed_invocation_deadline_and_stream_overflow_map_to_terminal() {
        use std::time::{Duration, Instant};

        let mut runtime = runtime();
        make_ready(&mut runtime);
        let id = InvocationId::new("inv-timed").unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        runtime
            .register_dispatched_invocation_with_timing(
                id.clone(),
                "lookup",
                InvocationOutputMode::Events,
                crate::InvocationTiming::new(Some(deadline), Duration::from_secs(1)),
            )
            .unwrap();
        assert_eq!(
            runtime.observe_invocation_deadline(&id, deadline),
            Ok(InvocationUpdate::LifecycleAction {
                invocation_id: id.clone(),
                action: crate::InvocationAction::CancelPending {
                    grace_deadline: deadline + Duration::from_secs(1),
                },
            })
        );
        assert!(matches!(
            runtime.observe_invocation_cancel_grace(&id, deadline + Duration::from_secs(1)),
            Ok(InvocationUpdate::Terminal {
                outcome: crate::TerminalOutcome {
                    outcome: crate::OutcomeKind::Unknown,
                    cause: Some(crate::CauseCategory::Deadline),
                    execution: crate::ExecutionKnowledge::PossiblyStarted,
                    ..
                },
                disposition: TerminalDisposition::Applied,
                ..
            })
        ));
        let lifecycle = runtime.invocation_lifecycle(&id).unwrap();
        assert_eq!(
            lifecycle.terminal().unwrap().outcome,
            crate::OutcomeKind::Unknown
        );
        assert_eq!(
            lifecycle.terminal().unwrap().cause,
            Some(crate::CauseCategory::Deadline)
        );

        let overflow_id = InvocationId::new("inv-overflow").unwrap();
        runtime
            .register_dispatched_invocation(
                overflow_id.clone(),
                "lookup",
                InvocationOutputMode::Events,
            )
            .unwrap();
        let update = runtime
            .fail_invocation_stream_overflow(&overflow_id)
            .unwrap();
        assert!(matches!(
            update,
            InvocationUpdate::Terminal {
                outcome: crate::TerminalOutcome {
                    outcome: crate::OutcomeKind::Failed,
                    cause: Some(crate::CauseCategory::ResourceExhausted),
                    execution: crate::ExecutionKnowledge::PossiblyStarted,
                    ..
                },
                disposition: TerminalDisposition::Applied,
                ..
            }
        ));
        assert!(runtime.admission().is_ready());
        assert!(matches!(
            runtime.fail_invocation_stream_overflow(&overflow_id),
            Ok(InvocationUpdate::Diagnostic(_))
        ));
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
    fn invocation_scoped_protocol_errors_terminalize_without_closing_generation() {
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
        let update = runtime
            .process_server_frame(server(event(4, true), "event-duplicate"))
            .unwrap();
        assert!(matches!(
            update,
            ConnectRuntimeUpdate::Invocation(InvocationUpdate::Terminal {
                outcome: crate::TerminalOutcome {
                    outcome: crate::OutcomeKind::Failed,
                    cause: Some(crate::CauseCategory::ProtocolError),
                    execution: crate::ExecutionKnowledge::PossiblyStarted,
                    ..
                },
                disposition: TerminalDisposition::Applied,
                ..
            })
        ));
        assert!(runtime.admission().is_ready());
        assert_eq!(
            runtime.buffered_event_count(&InvocationId::new("inv-1").unwrap()),
            Some(1)
        );
    }

    #[test]
    fn malformed_invocation_correlation_id_fails_generation_gate() {
        let mut runtime = runtime();
        make_ready(&mut runtime);
        let malformed = server_frame::Body::Accepted(wire::Accepted {
            invocation_id: None,
        });
        assert_eq!(
            runtime.process_server_frame(server(malformed, "accepted-without-id")),
            Err(RuntimeFrameError::InvalidInvocationId)
        );
        assert!(!runtime.admission().is_ready());
    }

    #[test]
    fn invalid_terminal_semantics_is_invocation_scoped() {
        let mut runtime = runtime();
        make_ready(&mut runtime);
        let id = InvocationId::new("inv-1").unwrap();
        runtime
            .register_dispatched_invocation(id.clone(), "lookup", InvocationOutputMode::Events)
            .unwrap();
        let invalid = server_frame::Body::Terminal(wire::Terminal {
            invocation_id: Some(wire::Id {
                value: "inv-1".to_owned(),
            }),
            outcome: Some(wire::TerminalOutcome {
                outcome: wire::OutcomeKind::OutcomeUnspecified as i32,
                cause: wire::CauseCategory::CauseUnspecified as i32,
                execution: wire::ExecutionKnowledge::PossiblyStarted as i32,
                result: None,
                safe_message: String::new(),
                diagnostic_id: String::new(),
                retry_hint: false,
                target_code_namespace: String::new(),
                target_code: String::new(),
            }),
        });
        assert_eq!(
            runtime.process_server_frame(server(invalid, "terminal-invalid")),
            Err(RuntimeFrameError::InvalidTerminalSemantics)
        );
        assert!(runtime.admission().is_ready());
        assert_eq!(runtime.invocation_lifecycle(&id).unwrap().terminal(), None);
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
        assert!(matches!(
            runtime.pop_buffered_event(&id),
            Some(InvocationUpdate::OperationEvent { .. })
        ));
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
