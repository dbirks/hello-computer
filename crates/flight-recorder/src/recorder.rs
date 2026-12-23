use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        LockResult, Mutex, MutexGuard,
        mpsc::{SyncSender, sync_channel},
    },
    thread::{self, JoinHandle},
    time::Instant,
};

use agent_types::{Annotation, Frame, Recorder, RunSummary, TraceEvent};
use tracing::warn;

use crate::{
    RecorderError,
    frames::{FrameJob, frame_loop},
    paths::create_run_dir,
    summary::SummaryState,
};

const FRAME_QUEUE_CAPACITY: usize = 8;

/// A recorder which writes one run directory and never fails the agent run.
pub struct FileRecorder {
    run_dir: PathBuf,
    state: Mutex<RecorderState>,
    frames: Mutex<FrameWorker>,
    finish_lock: Mutex<()>,
}

impl std::fmt::Debug for FileRecorder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FileRecorder")
            .field("run_dir", &self.run_dir)
            .finish_non_exhaustive()
    }
}

struct RecorderState {
    trace: File,
    started: Instant,
    summary: SummaryState,
    finished: bool,
}

struct FrameWorker {
    sender: Option<SyncSender<FrameJob>>,
    thread: Option<JoinHandle<()>>,
}

impl FileRecorder {
    /// Creates a unique UTC-stamped run directory below `root`.
    pub fn create(root: &Path, goal: &str) -> Result<Self, RecorderError> {
        fs::create_dir_all(root)?;
        let run_dir = create_run_dir(root, goal)?;
        fs::create_dir(run_dir.join("frames"))?;
        let trace = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(run_dir.join("trace.jsonl"))?;
        let (sender, receiver) = sync_channel(FRAME_QUEUE_CAPACITY);
        let worker_dir = run_dir.clone();
        let thread = thread::Builder::new()
            .name("flight-recorder-frames".to_owned())
            .spawn(move || frame_loop(receiver, worker_dir))?;
        Ok(Self {
            run_dir,
            state: Mutex::new(RecorderState {
                trace,
                started: Instant::now(),
                summary: SummaryState::new(goal),
                finished: false,
            }),
            frames: Mutex::new(FrameWorker {
                sender: Some(sender),
                thread: Some(thread),
            }),
            finish_lock: Mutex::new(()),
        })
    }

    #[must_use]
    pub fn run_dir(&self) -> &Path {
        &self.run_dir
    }

    /// Drains pending screenshots, finalizes the running totals, and writes
    /// `summary.json`. Failures are logged because recording must not fail a run.
    pub fn finish(&self, passed: Option<bool>) -> RunSummary {
        let _finish_guard = recover_lock(self.finish_lock.lock(), "finish lock");
        let (sender, thread) = {
            let mut worker = recover_lock(self.frames.lock(), "frame worker");
            (worker.sender.take(), worker.thread.take())
        };
        // Dropping the last sender closes the channel after any in-flight sends.
        drop(sender);
        if let Some(thread) = thread
            && thread.join().is_err()
        {
            warn!("flight recorder frame thread panicked");
        }
        let summary = {
            let mut state = recover_lock(self.state.lock(), "recorder state");
            if state.finished {
                state.summary.summary.clone()
            } else {
                state.finished = true;
                let duration = elapsed_millis(state.started);
                state.summary.finish(passed, duration)
            }
        };
        write_summary(&self.run_dir, &summary);
        summary
    }

    /// Sets the separately accounted system-prompt size. The default is zero.
    pub fn set_system_prompt_tokens(&self, tokens: u32) {
        let finished_summary = {
            let mut state = recover_lock(self.state.lock(), "recorder state");
            state.summary.summary.system_prompt_tokens = tokens;
            state.finished.then(|| state.summary.summary.clone())
        };
        if let Some(summary) = finished_summary {
            write_summary(&self.run_dir, &summary);
        }
    }
}

impl Recorder for FileRecorder {
    fn record(&self, event: &TraceEvent) {
        let mut state = recover_lock(self.state.lock(), "recorder state");
        if state.finished {
            warn!("ignoring flight recorder event after finish");
            return;
        }
        state.summary.observe(event);
        let t_ms = elapsed_millis(state.started);
        let mut value = match serde_json::to_value(event) {
            Ok(value) => value,
            Err(error) => {
                warn!("could not serialize flight recorder event: {error}");
                return;
            }
        };
        let Some(object) = value.as_object_mut() else {
            warn!("flight recorder event did not serialize as an object");
            return;
        };
        object.insert("t_ms".to_owned(), serde_json::Value::from(t_ms));
        let line = match serde_json::to_string(&value) {
            Ok(line) => line,
            Err(error) => {
                warn!("could not encode flight recorder event: {error}");
                return;
            }
        };
        if let Err(error) = writeln!(state.trace, "{line}").and_then(|()| state.trace.flush()) {
            warn!("could not append flight recorder trace: {error}");
        }
    }

    fn frame(&self, tick: u32, frame: &Frame, note: Option<&Annotation>) {
        let sender = recover_lock(self.frames.lock(), "frame worker")
            .sender
            .clone();
        let Some(sender) = sender else {
            warn!("ignoring flight recorder frame after finish");
            return;
        };
        let job = FrameJob {
            tick,
            frame: frame.clone(),
            note: note.cloned(),
        };
        // SyncSender::send applies backpressure when all eight slots are full.
        if let Err(error) = sender.send(job) {
            warn!("could not queue flight recorder frame: {error}");
        }
    }
}

impl Drop for FileRecorder {
    fn drop(&mut self) {
        let worker = match self.frames.get_mut() {
            Ok(worker) => worker,
            Err(poisoned) => {
                warn!("frame worker was poisoned; recovering its contents");
                poisoned.into_inner()
            }
        };
        drop(worker.sender.take());
        if let Some(thread) = worker.thread.take()
            && thread.join().is_err()
        {
            warn!("flight recorder frame thread panicked");
        }
    }
}

fn recover_lock<'a, T>(result: LockResult<MutexGuard<'a, T>>, name: &str) -> MutexGuard<'a, T> {
    match result {
        Ok(guard) => guard,
        Err(poisoned) => {
            warn!("{name} was poisoned; recovering its contents");
            poisoned.into_inner()
        }
    }
}

fn elapsed_millis(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn write_summary(run_dir: &Path, summary: &RunSummary) {
    let encoded = match serde_json::to_vec_pretty(summary) {
        Ok(encoded) => encoded,
        Err(error) => {
            warn!("could not encode run summary: {error}");
            return;
        }
    };
    if let Err(error) = fs::write(run_dir.join("summary.json"), encoded) {
        warn!("could not write run summary: {error}");
    }
}
