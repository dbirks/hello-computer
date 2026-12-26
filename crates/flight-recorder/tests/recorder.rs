use std::{
    collections::BTreeMap,
    fs,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
    time::Duration,
};

use agent_types::{Frame, Recorder, TraceEvent, Usage};
use flight_recorder::FileRecorder;
use image::{Rgb, RgbImage};
use serde_json::Value;

fn usage(prompt: u32, cached: u32, completion: u32) -> Usage {
    Usage {
        prompt_tokens: prompt,
        cached_tokens: cached,
        completion_tokens: completion,
    }
}

#[test]
fn run_names_are_safe_and_collisions_get_suffixes() {
    let root = tempfile::tempdir().unwrap();
    let first = FileRecorder::create(root.path(), " Hello,   WORLD! ").unwrap();
    let first_name = first.run_dir().file_name().unwrap().to_string_lossy();
    assert!(first_name.ends_with("_hello-world"), "{first_name}");

    // Retry across a second boundary if necessary: the collision assertion is
    // only meaningful when both names have the same timestamp.
    let second = FileRecorder::create(root.path(), " Hello,   WORLD! ").unwrap();
    let second_name = second.run_dir().file_name().unwrap().to_string_lossy();
    if first_name[..15] == second_name[..15] {
        assert!(second_name.ends_with("_hello-world-2"), "{second_name}");
    } else {
        let third = FileRecorder::create(root.path(), " Hello,   WORLD! ").unwrap();
        let third_name = third.run_dir().file_name().unwrap().to_string_lossy();
        assert_ne!(first_name, third_name);
        assert_ne!(second_name, third_name);
    }

    let empty = FileRecorder::create(root.path(), "---").unwrap();
    assert!(
        empty
            .run_dir()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .ends_with("_run")
    );
}

#[test]
fn trace_lines_have_time_and_parse_back() {
    let root = tempfile::tempdir().unwrap();
    let recorder = FileRecorder::create(root.path(), "trace").unwrap();
    recorder.record(&TraceEvent::PlannerResponse {
        tick: 4,
        text: "hello".to_owned(),
        latency_ms: 12,
        usage: usage(10, 2, 3),
        action_ready_ms: None,
        waited_ms: None,
    });
    recorder.finish(None);
    let trace = fs::read_to_string(recorder.run_dir().join("trace.jsonl")).unwrap();
    let line = trace.lines().next().unwrap();
    let mut value: Value = serde_json::from_str(line).unwrap();
    assert!(value.get("t_ms").and_then(Value::as_u64).is_some());
    value.as_object_mut().unwrap().remove("t_ms");
    let event: TraceEvent = serde_json::from_value(value).unwrap();
    assert!(matches!(event, TraceEvent::PlannerResponse { tick: 4, .. }));
}

#[test]
fn summary_uses_running_event_totals() {
    let root = tempfile::tempdir().unwrap();
    let recorder = FileRecorder::create(root.path(), "math").unwrap();
    recorder.set_system_prompt_tokens(123);
    for (tick, latency) in [(1, 10), (2, 30), (3, 20)] {
        recorder.record(&TraceEvent::PlannerResponse {
            tick,
            text: "answer".to_owned(),
            latency_ms: latency,
            usage: usage(100, 25, 5),
            action_ready_ms: None,
            waited_ms: None,
        });
    }
    recorder.record(&TraceEvent::DeciderTick {
        tick: 2,
        answers: BTreeMap::new(),
        latency_ms: 5,
        usage: usage(50, 10, 2),
    });
    recorder.record(&TraceEvent::DeciderTick {
        tick: 3,
        answers: BTreeMap::new(),
        latency_ms: 15,
        usage: usage(50, 10, 2),
    });
    recorder.record(&TraceEvent::Ledger {
        tick: 1,
        line: "abcd".to_owned(),
    });
    recorder.record(&TraceEvent::Ledger {
        tick: 1,
        line: "MISTAKE: bad".to_owned(),
    });
    recorder.record(&TraceEvent::Compaction {
        before_tokens: 1,
        after_tokens: 1,
    });
    recorder.record(&TraceEvent::Ledger {
        tick: 2,
        line: "12345678".to_owned(),
    });
    recorder.record(&TraceEvent::Escalation {
        tick: 2,
        reason: "confirm".to_owned(),
    });
    recorder.record(&TraceEvent::Escalation {
        tick: 2,
        reason: "confirm".to_owned(),
    });
    let summary = recorder.finish(Some(true));
    assert_eq!(summary.ticks, 3);
    assert_eq!(summary.planner_calls, 3);
    assert_eq!(summary.decider_calls, 2);
    assert_eq!(summary.planner_p50_ms, 20);
    assert_eq!(summary.planner_p95_ms, 30);
    assert_eq!(summary.decider_p50_ms, 5);
    assert_eq!(summary.decider_p95_ms, 15);
    assert_eq!(summary.prompt_tokens, 400);
    assert_eq!(summary.cached_tokens, 95);
    assert_eq!(summary.completion_tokens, 19);
    assert_eq!(summary.escalations.get("confirm"), Some(&2));
    assert_eq!(summary.repeated_mistakes, 1);
    assert_eq!(summary.max_ledger_tokens, 4);
    assert_eq!(summary.system_prompt_tokens, 123);
    assert_eq!(summary.passed, Some(true));
    let written: agent_types::RunSummary =
        serde_json::from_slice(&fs::read(recorder.run_dir().join("summary.json")).unwrap())
            .unwrap();
    assert_eq!(written, summary);
}

#[test]
fn finish_drains_queued_frames() {
    let root = tempfile::tempdir().unwrap();
    let recorder = FileRecorder::create(root.path(), "frames").unwrap();
    let frame = Frame {
        image: Arc::new(RgbImage::from_pixel(8, 8, Rgb([1, 2, 3]))),
        capture_time: Duration::ZERO,
    };
    for tick in 0..20 {
        recorder.frame(tick, &frame, None);
    }
    recorder.finish(None);
    for tick in 0..20 {
        let path = recorder
            .run_dir()
            .join("frames")
            .join(format!("tick_{tick:03}_raw.png"));
        assert!(path.exists());
    }
}

#[test]
fn recording_after_finish_does_not_panic() {
    let root = tempfile::tempdir().unwrap();
    let recorder = FileRecorder::create(root.path(), "after").unwrap();
    recorder.finish(None);
    let result = catch_unwind(AssertUnwindSafe(|| {
        recorder.record(&TraceEvent::RunFinished {
            outcome: "late".to_owned(),
            message: "late".to_owned(),
        });
    }));
    assert!(result.is_ok());
}
