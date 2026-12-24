//! The trace side of the head start: the early call's recorder wrapper and
//! the `waited_ms` fill-in.

use std::sync::{Arc, Mutex};

use agent_types::{Annotation, Frame, Recorder, SessionEvent, TraceEvent};
use tokio::sync::broadcast;

/// Records the early call's trace like every other call, but holds the
/// response back until the engine knows whether the call is kept: a kept
/// response is recorded with `waited_ms`, the wall time the user really
/// waited; a dropped one is dropped with the call. The request goes out at
/// once, so a dropped call still shows its request in the trace.
pub(super) struct HeadStartTrace {
    recorder: Arc<dyn Recorder>,
    events: broadcast::Sender<SessionEvent>,
    held: Mutex<Option<TraceEvent>>,
}

impl HeadStartTrace {
    pub(super) fn new(
        recorder: Arc<dyn Recorder>,
        events: broadcast::Sender<SessionEvent>,
    ) -> Self {
        Self {
            recorder,
            events,
            held: Mutex::new(None),
        }
    }

    /// The held response, for the engine to record once the call is kept.
    pub(super) fn take_held(&self) -> Option<TraceEvent> {
        self.held
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }
}

impl Recorder for HeadStartTrace {
    fn record(&self, event: &TraceEvent) {
        if matches!(event, TraceEvent::PlannerResponse { .. }) {
            let mut held = self
                .held
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *held = Some(event.clone());
            return;
        }
        self.recorder.record(event);
        let _ = self.events.send(SessionEvent::Trace {
            event: event.clone(),
        });
    }

    fn frame(&self, tick: u32, frame: &Frame, note: Option<&Annotation>) {
        self.recorder.frame(tick, frame, note);
    }
}

/// The held response with `waited_ms` filled in, so a kept head-start call
/// traces the latency the user really waited next to the planner's own.
pub(super) fn with_waited(event: TraceEvent, waited_ms: u64) -> TraceEvent {
    match event {
        TraceEvent::PlannerResponse {
            tick,
            text,
            latency_ms,
            usage,
            action_ready_ms,
            ..
        } => TraceEvent::PlannerResponse {
            tick,
            text,
            latency_ms,
            usage,
            action_ready_ms,
            waited_ms: Some(waited_ms),
        },
        other => other,
    }
}
