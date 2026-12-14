use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use router_core::{
    ConnectRuntime, DiagnosticEvent, DiagnosticKind, DiagnosticSink, GenerationId, InvocationId,
    RuntimeDiagnostic, RuntimeDiagnosticKind,
};

static NEXT_CONNECTION_ID: AtomicU64 = AtomicU64::new(1);

pub(super) struct ConnectDiagnostics {
    sink: Arc<DiagnosticSink>,
    pub(super) connection_id: u64,
    generation_id: Option<GenerationId>,
}

impl ConnectDiagnostics {
    pub(super) fn new(sink: Arc<DiagnosticSink>) -> Self {
        Self {
            sink,
            connection_id: NEXT_CONNECTION_ID.fetch_add(1, Ordering::Relaxed),
            generation_id: None,
        }
    }

    // Keep the validated ID even if Core later discards admission state on failure.
    pub(super) fn observe_admission(&mut self, runtime: &ConnectRuntime) {
        if self.generation_id.is_none() {
            if let Some(admitted) = runtime.admission().admitted_generation() {
                self.generation_id = Some(admitted.handshake().generation_id().clone());
                self.record(DiagnosticKind::GenerationAdmitted);
            }
        }
    }

    pub(super) fn record(&self, kind: DiagnosticKind) {
        self.record_correlated(kind, None);
    }

    pub(super) fn invocation_anomaly(&self, diagnostic: &RuntimeDiagnostic) {
        let (kind, invocation_id) = match diagnostic.kind {
            // The ID was supplied by the peer and did not match a registered invocation.
            RuntimeDiagnosticKind::UnknownInvocation => (DiagnosticKind::UnknownInvocation, None),
            RuntimeDiagnosticKind::DuplicateAccepted
            | RuntimeDiagnosticKind::DuplicateStarted
            | RuntimeDiagnosticKind::DuplicateTerminal => (
                DiagnosticKind::DuplicateInvocation,
                diagnostic.invocation_id.clone(),
            ),
            RuntimeDiagnosticKind::EventAfterTerminal
            | RuntimeDiagnosticKind::ConflictingLateTerminal => return,
        };
        self.record_correlated(kind, invocation_id);
    }

    fn record_correlated(&self, kind: DiagnosticKind, invocation_id: Option<InvocationId>) {
        self.sink.record(
            DiagnosticEvent::new(kind, self.generation_id.clone(), invocation_id)
                .with_connection_id(self.connection_id),
        );
    }
}
