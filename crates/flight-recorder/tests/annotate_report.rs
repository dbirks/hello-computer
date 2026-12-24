use std::{fs, sync::Arc, time::Duration};

use agent_types::{Annotation, Frame, NormBox, NormPoint, Recorder, TraceEvent};
use flight_recorder::{FileRecorder, annotate, write_html_report};
use image::{Rgb, RgbImage};

fn frame(width: u32, height: u32) -> Frame {
    Frame {
        image: Arc::new(RgbImage::from_pixel(width, height, Rgb([10, 20, 30]))),
        capture_time: Duration::ZERO,
    }
}

#[test]
fn annotation_adds_banner_without_changing_other_pixels() {
    let original = frame(80, 60);
    let plain = annotate(&original, &Annotation::default());
    assert_eq!(plain.dimensions(), (80, 88));
    assert_eq!(plain.get_pixel(0, 0), &Rgb([51, 51, 51]));
    for y in 0..60 {
        for x in 0..80 {
            assert_eq!(plain.get_pixel(x, y + 28), original.image.get_pixel(x, y));
        }
    }

    let note = Annotation {
        banner: "click Compose".to_owned(),
        bbox: Some(NormBox::new(0.25, 0.25, 0.75, 0.75)),
        point: Some(NormPoint::new(0.5, 0.5)),
    };
    let drawn = annotate(&original, &note);
    assert_eq!(drawn.get_pixel(20, 43), &Rgb([0, 255, 0]));
    assert_eq!(drawn.get_pixel(40, 58), &Rgb([10, 20, 30]));
    assert_eq!(drawn.get_pixel(37, 57), &Rgb([255, 0, 0]));
    assert!((0..80).any(|x| (0..28).any(|y| drawn.get_pixel(x, y) == &Rgb([255, 255, 255]))));
}

#[test]
fn report_escapes_goal_and_uses_relative_lazy_images() {
    let root = tempfile::tempdir().unwrap();
    let recorder = FileRecorder::create(root.path(), "<script>alert('goal')</script>").unwrap();
    recorder.record(&TraceEvent::RunStarted {
        goal: "<script>alert('goal')</script>".to_owned(),
        policy: "test".to_owned(),
    });
    recorder.record(&TraceEvent::PlannerResponse {
        tick: 1,
        text: "<script>model</script>".to_owned(),
        latency_ms: 9,
        usage: agent_types::Usage::default(),
        action_ready_ms: None,
        waited_ms: None,
    });
    recorder.record(&TraceEvent::ActionExec {
        tick: 1,
        action: agent_types::Action::Wait { ms: 1 },
        target: "<b>target</b>".to_owned(),
        took_ms: 2,
    });
    recorder.record(&TraceEvent::Escalation {
        tick: 1,
        reason: "<script>reason</script>".to_owned(),
    });
    recorder.record(&TraceEvent::Ledger {
        tick: 1,
        line: "MISTAKE <script>".to_owned(),
    });
    let note = Annotation {
        banner: "tick".to_owned(),
        ..Annotation::default()
    };
    recorder.frame(1, &frame(40, 30), Some(&note));
    recorder.finish(Some(false));
    let report = write_html_report(recorder.run_dir()).unwrap();
    let html = fs::read_to_string(report).unwrap();
    assert!(!html.contains("<script>"));
    assert!(html.contains("&lt;script&gt;"));
    assert!(html.contains("loading=\"lazy\""));
    assert!(html.contains("frames/tick_001_annotated.png"));
    assert!(html.contains("class=\"escalation\""));
    assert!(html.contains("class=\"mistake\""));
    assert!(html.contains("9 ms; action 2 ms"));
    assert!(html.contains("prefers-color-scheme:dark"));
}
