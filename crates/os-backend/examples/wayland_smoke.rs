#[cfg(feature = "wayland")]
use std::{env, path::Path};

#[cfg(feature = "wayland")]
use agent_types::{DesktopBackend, MouseButton, NormPoint};
#[cfg(feature = "wayland")]
use anyhow::{Context as _, bail};
#[cfg(feature = "wayland")]
use os_backend::wayland::WaylandBackend;

#[cfg(feature = "wayland")]
const TEXT: &str = "é✓";

#[cfg(feature = "wayland")]
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match env::var("HELLO_SANDBOX") {
        Ok(value) if value == "1" => {}
        _ => bail!("wayland_smoke refuses to run unless HELLO_SANDBOX=1"),
    }
    let mut args = env::args_os().skip(1);
    let output = args
        .next()
        .context("usage: wayland_smoke <output.png> <x-fraction> <y-fraction> [text]")?;
    let x = args
        .next()
        .context("missing x fraction")?
        .to_string_lossy()
        .parse::<f64>()
        .context("x fraction is not a number")?;
    let y = args
        .next()
        .context("missing y fraction")?
        .to_string_lossy()
        .parse::<f64>()
        .context("y fraction is not a number")?;
    let text = args
        .next()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| TEXT.to_owned());

    let backend = WaylandBackend::connect()?;
    let size = backend.screen_size().await?;
    let frame = backend.capture().await?;
    frame
        .image
        .save(&output)
        .context("could not save captured PNG")?;
    println!(
        "FRAME_SIZE={}x{}",
        frame.image.width(),
        frame.image.height()
    );
    println!("SCREEN_SIZE={}x{}", size.width, size.height);
    println!("GEOMETRY={:?}", backend.geometry());
    println!(
        "CAPTURE_MS={:.3}",
        frame.capture_time.as_secs_f64() * 1000.0
    );
    println!("PNG={}", Path::new(&output).display());

    let point = NormPoint::new(x, y);
    backend.move_pointer(point).await?;
    backend.click(point, MouseButton::Left, 1).await?;
    println!("CLICKED={x},{y}");
    backend.type_text(&text).await?;
    println!("TYPED_TEXT={text}");
    // Test hook: keep the backend session (and with it any clipboard state
    // type_text restored) alive for a while, so a checker can inspect the
    // clipboard while this session still owns it. Unset in normal runs.
    if let Ok(seconds) = env::var("HELLO_SMOKE_HOLD_SECONDS") {
        let seconds: u64 = seconds
            .parse()
            .context("HELLO_SMOKE_HOLD_SECONDS is not a number")?;
        println!("HOLDING={seconds}");
        tokio::time::sleep(std::time::Duration::from_secs(seconds)).await;
    }
    Ok(())
}

#[cfg(not(feature = "wayland"))]
fn main() {}
