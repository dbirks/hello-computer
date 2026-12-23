//! The factory the real service uses: the desktop, the planner policy, the
//! file recorder and the native voice client.

use std::{path::Path, sync::Arc};

use agent_types::{
    Annotation, Config, DesktopBackend, Frame, Recorder, TraceEvent, config::VoiceConfig,
};
use anyhow::{Result, anyhow};
use core_engine::{DirectPolicy, Policy};
use flight_recorder::FileRecorder;
use model_clients::{planner::ChatClient, voice::VoiceClient};

// The backend choice is shared with the rest of the CLI; from here that is
// two levels up, in both the binary and the test target.
use super::super::connect_backend;
use super::{BoxFuture, ServiceFactory, VoiceParts, voice::PwRecordMic};

/// Builds the real pieces. Every method turns a problem into a sentence with
/// a next step, the way the rest of the CLI does.
pub struct RealFactory;

impl ServiceFactory for RealFactory {
    fn backend(&self, display: Option<&str>) -> Result<Arc<dyn DesktopBackend>> {
        // X11 when a display is named, otherwise the Wayland session when
        // there is one, otherwise X11.
        connect_backend(display)
    }

    fn policy(&self, config: &Config) -> Result<Box<dyn Policy>> {
        let chat = Arc::new(ChatClient::new(&config.planner).map_err(|error| {
            anyhow!(
                "could not set up the planner client: {error}. Check the [planner] section \
                 of the config and the PLANNER_* environment variables, then try again."
            )
        })?);
        Ok(Box::new(DirectPolicy::new(chat)))
    }

    fn recorder(&self, goal: &str, config: &Config) -> Result<Arc<dyn Recorder>> {
        let recorder =
            FileRecorder::create(Path::new(&config.recorder.dir), goal).map_err(|error| {
                anyhow!(
                    "could not create a run directory under {}: {error}. Check that the \
                     directory exists and is writable, then try again.",
                    config.recorder.dir
                )
            })?;
        Ok(Arc::new(FinishingRecorder(recorder)))
    }

    fn voice<'a>(&'a self, config: &'a VoiceConfig) -> BoxFuture<'a, Result<VoiceParts>> {
        Box::pin(async move {
            let session = VoiceClient::connect(config).await.map_err(|error| {
                anyhow!(
                    "could not reach the voice server: {error}. Check the [voice] section \
                     of the config and the VOICE_WS_URL environment variable, then try \
                     again."
                )
            })?;
            let mic = PwRecordMic::spawn()?;
            Ok(VoiceParts {
                session: Box::new(session),
                mic: Box::new(mic),
            })
        })
    }
}

/// Wraps a file recorder so the run summary and the HTML report are written
/// when the run ends. The `Recorder` trait has no `finish`, and the service
/// has no other place to call it, so the last reference dropping does it.
struct FinishingRecorder(FileRecorder);

impl Recorder for FinishingRecorder {
    fn record(&self, event: &TraceEvent) {
        self.0.record(event);
    }

    fn frame(&self, tick: u32, frame: &Frame, note: Option<&Annotation>) {
        self.0.frame(tick, frame, note);
    }
}

impl Drop for FinishingRecorder {
    fn drop(&mut self) {
        // Writes summary.json; recording must never fail a run, so problems
        // are logged inside.
        self.0.finish(None);
        match flight_recorder::write_html_report(self.0.run_dir()) {
            Ok(report) => tracing::info!("run report written to {}", report.display()),
            Err(error) => tracing::warn!("could not write the run report: {error}"),
        }
    }
}
