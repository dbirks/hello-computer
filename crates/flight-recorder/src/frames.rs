use std::path::PathBuf;

use agent_types::{Annotation, Frame};
use tracing::warn;

use crate::annotate;

pub(crate) struct FrameJob {
    pub tick: u32,
    pub frame: Frame,
    pub note: Option<Annotation>,
}

pub(crate) fn frame_loop(receiver: std::sync::mpsc::Receiver<FrameJob>, run_dir: PathBuf) {
    while let Ok(job) = receiver.recv() {
        let stem = format!("tick_{:03}", job.tick);
        let raw_path = run_dir.join("frames").join(format!("{stem}_raw.png"));
        if let Err(error) = job.frame.image.save(&raw_path) {
            warn!("could not save raw frame {}: {error}", raw_path.display());
        }
        if let Some(note) = job.note {
            let annotated_path = run_dir.join("frames").join(format!("{stem}_annotated.png"));
            if let Err(error) = annotate(&job.frame, &note).save(&annotated_path) {
                warn!(
                    "could not save annotated frame {}: {error}",
                    annotated_path.display()
                );
            }
        }
    }
}
