//! End-to-end companion runtime wiring.

use std::{
    path::Path,
    sync::{atomic::Ordering, Arc},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};
use image::ImageFormat;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{
    capture::{AudioSink, AudioSource, CapturedFrame, FrameSource},
    config::AppConfig,
    cua::{
        grounder::OpenAiVisionGrounder,
        mcp_client::StdioMcpClient,
        router::CuaRouter,
        safety::{serve_control_socket, ControlCommand, KillSwitch, SafetyGate},
    },
    minicpm::client::{DuplexClient, DuplexControl},
    trace::TraceRecorder,
    ui::PillUi,
};

#[derive(Debug, Clone, Default)]
pub struct RuntimeOptions {
    pub headless: bool,
    pub replay_wav: Option<std::path::PathBuf>,
    pub frame_path: Option<std::path::PathBuf>,
    pub max_duration_secs: Option<u64>,
    pub single_session: bool,
    pub kill_switch: Option<KillSwitch>,
    pub shutdown: Option<CancellationToken>,
}

/// Decode a static image into the two representations used by the runtime.
pub async fn load_static_frame(path: &Path) -> Result<CapturedFrame> {
    let image = image::open(path)
        .with_context(|| format!("failed to decode static frame {}", path.display()))?;
    let width = image.width();
    let height = image.height();

    let mut jpeg = std::io::Cursor::new(Vec::new());
    image
        .to_rgb8()
        .write_to(&mut jpeg, ImageFormat::Jpeg)
        .with_context(|| format!("failed to encode JPEG frame {}", path.display()))?;
    let mut png = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut png, ImageFormat::Png)
        .with_context(|| format!("failed to encode PNG frame {}", path.display()))?;

    let captured_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0);
    Ok(CapturedFrame {
        jpeg_bytes: jpeg.into_inner(),
        full_res_png: Some(png.into_inner()),
        width,
        height,
        captured_at_ms,
    })
}

async fn bridge_control_commands(
    mut commands: mpsc::UnboundedReceiver<ControlCommand>,
    client: Arc<DuplexClient>,
    audio_in: Arc<dyn AudioSource>,
    shutdown: CancellationToken,
) {
    let duplex_tx = client.control_sender();
    let tts_enabled = client.tts_enabled();
    let mut muted = audio_in.is_muted();
    let mut tts = tts_enabled.load(Ordering::SeqCst);
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => return,
            command = commands.recv() => {
                let Some(command) = command else {
                    return;
                };
                let control = match command {
                    ControlCommand::Abort => DuplexControl::Abort,
                    ControlCommand::ToggleMute => {
                        muted = !muted;
                        DuplexControl::SetMuted(muted)
                    }
                    ControlCommand::ToggleTts => {
                        tts = !tts;
                        DuplexControl::SetTts(tts)
                    },
                };
                if duplex_tx.send(control).is_err() {
                    shutdown.cancel();
                    return;
                }
            }
        }
    }
}

async fn cancel_on_stop(shutdown: CancellationToken, max_duration_secs: Option<u64>) {
    match max_duration_secs {
        Some(seconds) => {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(seconds)) => {
                    tracing::info!(seconds, "runtime duration elapsed");
                }
                result = tokio::signal::ctrl_c() => {
                    match result {
                        Ok(()) => tracing::info!("Ctrl-C received"),
                        Err(error) => tracing::warn!(%error, "Ctrl-C handler failed"),
                    }
                }
            }
        }
        None => match tokio::signal::ctrl_c().await {
            Ok(()) => tracing::info!("Ctrl-C received"),
            Err(error) => tracing::warn!(%error, "Ctrl-C handler failed"),
        },
    }
    shutdown.cancel();
}

/// Run the duplex client, MCP router, control socket, and trace recorder together.
pub async fn run_companion(
    cfg: AppConfig,
    opts: RuntimeOptions,
    ui: Arc<dyn PillUi>,
    frames: Arc<dyn FrameSource>,
    audio_in: Arc<dyn AudioSource>,
    audio_out: Arc<dyn AudioSink>,
) -> Result<()> {
    let trace = if cfg.trace.output_path.trim().is_empty() {
        TraceRecorder::noop()
    } else {
        TraceRecorder::open(Path::new(&cfg.trace.output_path))
            .with_context(|| format!("failed to open trace output {}", cfg.trace.output_path))?
    };
    let safety = SafetyGate::new(cfg.safety.clone()).context("invalid safety configuration")?;
    let kill_switch = opts.kill_switch.clone().unwrap_or_default();
    let mcp = Arc::new(
        StdioMcpClient::spawn(&cfg.cua.mcp_binary, cfg.cua.tool_timeout_ms)
            .await
            .with_context(|| format!("failed to spawn MCP binary {}", cfg.cua.mcp_binary))?,
    );

    let grounder = OpenAiVisionGrounder::from_config_if_enabled(&cfg.grounder)
        .context("failed to initialize optional vision grounder")?;
    let router = Arc::new(CuaRouter::new(
        mcp,
        safety,
        Arc::clone(&ui),
        grounder,
        Some(Arc::clone(&frames)),
        kill_switch.clone(),
        trace.clone(),
        cfg.cua.clone(),
        cfg.ui.confirm_timeout_secs,
    ));
    let client = Arc::new(DuplexClient::new(
        cfg.minicpm.clone(),
        frames,
        Arc::clone(&audio_in),
        Arc::clone(&audio_out),
        ui,
        router,
        kill_switch.clone(),
        trace,
    ));

    let shutdown = opts.shutdown.clone().unwrap_or_default();
    let socket_path = cfg.resolved_control_socket();
    if let Some(parent) = socket_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent).with_context(|| {
            format!(
                "failed to create control socket directory {}",
                parent.display()
            )
        })?;
    }

    let (control_tx, control_rx) = mpsc::unbounded_channel();
    let bridge_shutdown = shutdown.clone();
    let bridge_client = Arc::clone(&client);
    let bridge_audio_in = Arc::clone(&audio_in);
    let bridge_task = tokio::spawn(async move {
        bridge_control_commands(control_rx, bridge_client, bridge_audio_in, bridge_shutdown).await;
    });

    let socket_shutdown = shutdown.clone();
    let socket_error_shutdown = shutdown.clone();
    // serve_control_socket triggers its KillSwitch before forwarding Abort.
    // Use a socket-local switch here so the forwarded DuplexControl::Abort is
    // the single abort path through DuplexClient (sharing this switch would
    // otherwise emit the abort event twice).
    let socket_kill_switch = KillSwitch::new();
    let socket_task = tokio::spawn(async move {
        let result =
            serve_control_socket(socket_path, socket_kill_switch, control_tx, socket_shutdown)
                .await;
        if let Err(error) = &result {
            tracing::warn!(%error, "control socket server stopped with error");
            socket_error_shutdown.cancel();
        }
        result
    });

    tracing::info!(
        headless = opts.headless,
        single_session = opts.single_session,
        "starting companion runtime"
    );
    let stop_task = tokio::spawn(cancel_on_stop(shutdown.clone(), opts.max_duration_secs));
    let run_result: Result<()> = if opts.single_session {
        client
            .run_session_once(shutdown.clone())
            .await
            .map_err(|error| anyhow::Error::new(error).context("duplex session failed"))
    } else {
        client.run_with_reconnect(shutdown.clone()).await;
        Ok(())
    };
    stop_task.abort();
    let _ = stop_task.await;

    // Cancellation is also the signal that makes the control socket remove its
    // filesystem entry. Flush playback before shutting down the other tasks.
    shutdown.cancel();
    audio_out.flush();
    let bridge_result = bridge_task.await;
    let socket_result = socket_task.await;

    let mut cleanup_error = None;
    match socket_result {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            cleanup_error = Some(anyhow::Error::new(error).context("control socket server failed"));
        }
        Err(error) => {
            cleanup_error = Some(anyhow::anyhow!("control socket task failed: {error}"));
        }
    }
    if let Err(error) = bridge_result {
        cleanup_error = Some(anyhow::anyhow!("control bridge task failed: {error}"));
    }
    if run_result.is_ok() {
        if let Some(error) = cleanup_error {
            return Err(error);
        }
    } else if let Some(error) = cleanup_error {
        tracing::warn!(%error, "cleanup after duplex session failed");
    }
    run_result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn static_frame_preserves_dimensions_and_encodes_both_formats() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("frame.png");
        image::RgbaImage::from_pixel(17, 11, image::Rgba([10, 20, 30, 255]))
            .save(&path)
            .unwrap();

        let frame = load_static_frame(&path).await.unwrap();
        assert_eq!((frame.width, frame.height), (17, 11));
        let jpeg =
            image::load_from_memory_with_format(&frame.jpeg_bytes, ImageFormat::Jpeg).unwrap();
        assert_eq!((jpeg.width(), jpeg.height()), (17, 11));
        let png = image::load_from_memory_with_format(
            frame.full_res_png.as_deref().unwrap(),
            ImageFormat::Png,
        )
        .unwrap();
        assert_eq!((png.width(), png.height()), (17, 11));
    }
}
