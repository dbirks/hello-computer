//! Flight recording, screenshot annotation, and offline run reports.

/// Errors which can be reported by recorder setup and report generation.
#[derive(Debug, thiserror::Error)]
pub enum RecorderError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("image error: {0}")]
    Image(#[from] image::ImageError),
}

pub mod annotate;
mod frames;
mod html;
mod paths;
pub mod recorder;
pub mod report;
mod summary;

pub use annotate::annotate;
pub use recorder::FileRecorder;
pub use report::write_html_report;
