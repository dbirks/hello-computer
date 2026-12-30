pub mod audio;
pub mod screen;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use thiserror::Error;

pub const SAMPLE_RATE_IN: u32 = 16_000;
pub const CHUNK_SAMPLES_16K: usize = 16_000;
pub const SAMPLE_RATE_OUT: u32 = 24_000;

#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("screen capture failed: {0}")]
    Screen(String),
    #[error("audio capture failed: {0}")]
    Audio(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone)]
pub struct CapturedFrame {
    pub jpeg_bytes: Vec<u8>,
    pub full_res_png: Option<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    pub captured_at_ms: u64,
}

#[async_trait::async_trait]
pub trait FrameSource: Send + Sync {
    async fn next_frame(&self) -> Result<CapturedFrame, CaptureError>;
    async fn latest_full_res(&self) -> Option<CapturedFrame>;
}

#[async_trait::async_trait]
pub trait AudioSource: Send + Sync {
    async fn next_chunk_16k(&self) -> Result<Vec<f32>, CaptureError>;
    fn set_muted(&self, muted: bool);
    fn is_muted(&self) -> bool;
}

pub trait AudioSink: Send + Sync {
    fn push_pcm_24k(&self, samples: &[f32]);
    fn flush(&self);
}

/// Deterministic mock frame source for unit tests and headless replay.
#[derive(Debug)]
pub struct StaticFrameSource {
    frame: CapturedFrame,
}

impl StaticFrameSource {
    pub fn new(frame: CapturedFrame) -> Self {
        Self { frame }
    }

    pub fn blank(width: u32, height: u32) -> Self {
        Self {
            frame: CapturedFrame {
                jpeg_bytes: vec![0xFF, 0xD8, 0xFF, 0xD9],
                full_res_png: None,
                width,
                height,
                captured_at_ms: 0,
            },
        }
    }
}

#[async_trait::async_trait]
impl FrameSource for StaticFrameSource {
    async fn next_frame(&self) -> Result<CapturedFrame, CaptureError> {
        Ok(self.frame.clone())
    }

    async fn latest_full_res(&self) -> Option<CapturedFrame> {
        Some(self.frame.clone())
    }
}

/// Silent mock audio source for unit tests and headless runs without a mic.
#[derive(Debug, Default)]
pub struct SilentAudioSource {
    muted: AtomicBool,
}

impl SilentAudioSource {
    pub fn new(muted: bool) -> Self {
        Self {
            muted: AtomicBool::new(muted),
        }
    }
}

#[async_trait::async_trait]
impl AudioSource for SilentAudioSource {
    async fn next_chunk_16k(&self) -> Result<Vec<f32>, CaptureError> {
        Ok(vec![0.0_f32; CHUNK_SAMPLES_16K])
    }

    fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::SeqCst);
    }

    fn is_muted(&self) -> bool {
        self.muted.load(Ordering::SeqCst)
    }
}

/// In-memory audio sink for tests and headless verification.
#[derive(Debug, Default)]
pub struct NullAudioSink {
    buffered_samples: Mutex<Vec<f32>>,
}

impl NullAudioSink {
    pub fn sample_count(&self) -> usize {
        self.buffered_samples.lock().map(|g| g.len()).unwrap_or(0)
    }
}

impl AudioSink for NullAudioSink {
    fn push_pcm_24k(&self, samples: &[f32]) {
        if let Ok(mut guard) = self.buffered_samples.lock() {
            guard.extend_from_slice(samples);
        }
    }

    fn flush(&self) {
        if let Ok(mut guard) = self.buffered_samples.lock() {
            guard.clear();
        }
    }
}
