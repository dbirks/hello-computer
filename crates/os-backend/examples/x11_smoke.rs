use std::{env, path::Path};

use agent_types::{DesktopBackend, Key, KeyCombo};
use anyhow::{Context as _, bail};
use os_backend::x11::X11Backend;

const TEXT: &str = "héllo ✓ wörld";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match env::var("HELLO_SANDBOX") {
        Ok(value) if value == "1" => {}
        _ => bail!("x11_smoke refuses to run unless HELLO_SANDBOX=1"),
    }
    let output = env::args_os()
        .nth(1)
        .context("usage: x11_smoke <output.png>")?;
    let backend = X11Backend::connect(None)?;
    let mut capture_times = Vec::with_capacity(30);
    let mut last_frame = None;
    for _ in 0..30 {
        let frame = backend.capture().await?;
        capture_times.push(frame.capture_time);
        last_frame = Some(frame);
    }
    capture_times.sort();
    let median = capture_times
        .get(capture_times.len() / 2)
        .copied()
        .context("no capture timings")?;
    println!("CAPTURE_MEDIAN_MS={:.3}", median.as_secs_f64() * 1000.0);
    let frame = last_frame.context("no captured frame")?;
    frame.image.save(&output).context("could not save PNG")?;
    println!("PNG={}", Path::new(&output).display());
    backend.type_text(TEXT).await?;
    backend
        .press(&KeyCombo {
            modifiers: Vec::new(),
            key: Key::Enter,
        })
        .await?;
    println!("TYPED_TEXT={TEXT}");
    Ok(())
}
