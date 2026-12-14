use std::num::NonZeroUsize;

use router_core::DiagnosticOverflowPolicy;

use super::*;

const EVENTS_PER_SECOND: NonZeroUsize = NonZeroUsize::new(1_000).unwrap();

pub(super) fn sink(capacity: Option<usize>) -> PyResult<Option<Arc<DiagnosticSink>>> {
    capacity
        .map(|capacity| {
            DiagnosticSink::new(
                capacity,
                DiagnosticOverflowPolicy::DropOldest,
                EVENTS_PER_SECOND,
            )
            .map(Arc::new)
            .map_err(|error| PyValueError::new_err(error.to_string()))
        })
        .transpose()
}

pub(super) fn transport(diagnostics: Option<&Arc<DiagnosticSink>>) -> PyResult<ConnectTransport> {
    let transport = ConnectTransport::new(TransportLimits::default()).map_err(to_py_err)?;
    Ok(match diagnostics {
        Some(sink) => transport.with_diagnostics(sink.clone()),
        None => transport,
    })
}

pub(super) fn drain(sink: Option<&DiagnosticSink>) -> PyResult<Option<String>> {
    let Some(sink) = sink else {
        return Ok(None);
    };
    let snapshot = sink.drain().map_err(to_py_err)?;
    let events: Vec<_> = snapshot
        .events
        .iter()
        .map(|event| event.safe_projection())
        .collect();
    let losses = snapshot.counters;
    Ok(Some(
        serde_json::json!({
            "events": events,
            "losses": {
                "evicted": losses.evicted,
                "rejected": losses.rejected,
                "rate_limited": losses.rate_limited,
                "unavailable": losses.unavailable,
            },
        })
        .to_string(),
    ))
}
