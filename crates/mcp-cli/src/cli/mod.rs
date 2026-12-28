//! The `agent` command line: argument parsing, logging and dispatch.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use agent_types::{Config, DesktopBackend};
use anyhow::{Result, anyhow};
use clap::{Parser, Subcommand};
use os_backend::x11::X11Backend;
use tracing_subscriber::EnvFilter;

mod probe;
mod recipe;
mod replay;
mod run;
// The test target reaches `serve` through this module.
pub(crate) mod serve;
mod wav_test;

/// Drive the desktop agent from a terminal.
#[derive(Parser)]
#[command(
    name = "agent",
    version,
    about = "A Linux computer-use agent. See docs/ARCHITECTURE.md.",
    arg_required_else_help = true
)]
pub struct Cli {
    /// Path to the config file.
    #[arg(long, value_name = "PATH", global = true)]
    config: Option<PathBuf>,

    /// Write log lines to stderr. RUST_LOG wins over this.
    #[arg(short = 'v', global = true)]
    pub verbose: bool,

    /// Check that the configured models answer, then exit.
    #[arg(long)]
    probe: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run one goal on the desktop.
    Run {
        /// What the agent should do, in words.
        goal: String,

        /// Approve risky steps without asking.
        #[arg(long)]
        yes: bool,

        /// The X11 display to use, for example :1. Defaults to the session display.
        #[arg(long, value_name = "DISPLAY")]
        display: Option<String>,

        /// Run the saved steps of this recipe file instead of planning fresh.
        #[arg(long, value_name = "FILE")]
        recipe: Option<PathBuf>,
    },

    /// Save a finished run as a recipe that `agent run --recipe` replays.
    Recipe {
        /// A run directory, such as runs/20260101-120000_example.
        run_dir: PathBuf,

        /// Where to write the recipe. Defaults to recipes/<goal name>.json.
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
    },

    /// Print a readable timeline of a finished run and write its HTML report.
    Replay {
        /// A run directory, such as runs/20260101-120000_example.
        run_dir: PathBuf,
    },

    /// Stream a WAV file to the voice server and print each intent it returns.
    WavTest {
        /// A 16 kHz mono PCM16 WAV file.
        file: PathBuf,

        /// Send the file as fast as the server accepts instead of at recording speed.
        #[arg(long)]
        fast: bool,
    },

    /// Run the background service: own the engine and accept socket clients.
    Serve {
        /// The X11 display to use, for example :1. Defaults to the session display.
        #[arg(long, value_name = "DISPLAY")]
        display: Option<String>,
    },

    /// Explain how to get the desktop interface.
    Ui,
}

/// Turns parsed arguments into an exit code. The exit code is 0 only where the
/// task finished cleanly.
pub async fn dispatch(cli: Cli) -> Result<u8> {
    if cli.probe && cli.command.is_some() {
        anyhow::bail!("--probe only checks the models and exits; drop the subcommand.");
    }
    let (config_path, explicit) = match &cli.config {
        Some(path) => (path.clone(), true),
        None => (PathBuf::from("config.toml"), false),
    };
    if explicit && !config_path.is_file() {
        anyhow::bail!(
            "no config file at {}. Copy config.example.toml to {} or point --config at an existing file.",
            config_path.display(),
            config_path.display()
        );
    }
    if let Some(command) = cli.command {
        return match command {
            Command::Run {
                goal,
                yes,
                display,
                recipe,
            } => {
                let config = load_config(&config_path)?;
                run::run(&goal, yes, display.as_deref(), recipe.as_deref(), &config).await
            }
            Command::Recipe { run_dir, out } => {
                recipe::recipe(&run_dir, out.as_deref())?;
                Ok(0)
            }
            Command::Replay { run_dir } => {
                replay::replay(&run_dir)?;
                Ok(0)
            }
            Command::WavTest { file, fast } => {
                let config = load_config(&config_path)?;
                wav_test::wav_test(&file, fast, &config).await
            }
            Command::Serve { display } => {
                let config = load_config(&config_path)?;
                serve::serve(display.as_deref(), &config).await
            }
            Command::Ui => Ok(ui()),
        };
    }
    if cli.probe {
        let config = load_config(&config_path)?;
        return probe::probe(&config).await;
    }
    anyhow::bail!(
        "nothing to do. Run `agent --help` for the commands, or `agent --probe` to check the models."
    )
}

/// The interface lives in its own program; say so and exit with 2.
fn ui() -> u8 {
    println!("The desktop interface is a separate program: hello-computer-ui.");
    println!("It is not part of this binary because it needs the GTK4 development files.");
    println!("Build it with:");
    println!("    cargo build --release -p desktop-ui");
    println!("Then start it with:");
    println!("    ./target/release/hello-computer-ui");
    2
}

/// Which desktop backend a run connects to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendChoice {
    X11,
    Wayland,
}

/// Picks the backend without connecting to anything: an explicit `--display`
/// means X11; otherwise a Wayland session (`WAYLAND_DISPLAY` set) means
/// Wayland; with neither, X11 is the default. Pure, so the choice can be
/// tested without a desktop.
#[must_use]
pub fn choose_backend(display: Option<&str>, wayland_display: Option<&str>) -> BackendChoice {
    match (display, wayland_display) {
        (Some(_), _) => BackendChoice::X11,
        (None, Some(wayland)) if !wayland.is_empty() => BackendChoice::Wayland,
        _ => BackendChoice::X11,
    }
}

/// Connects the backend the environment calls for, turning a problem into a
/// sentence with a next step.
///
/// Both backends construct synchronously, and `WaylandBackend::connect`
/// waits on the portal consent dialog, which can take minutes. The blocking
/// work therefore runs on a plain thread of its own and this function only
/// awaits the result: a tokio worker that blocks that long freezes the
/// tasks scheduled on it, and blocking on a runtime from inside a task
/// panics outright.
pub async fn connect_backend(display: Option<&str>) -> Result<Arc<dyn DesktopBackend>> {
    let wayland = std::env::var("WAYLAND_DISPLAY").ok();
    match choose_backend(display, wayland.as_deref()) {
        BackendChoice::Wayland => connect_wayland_backend().await,
        BackendChoice::X11 => connect_x11_backend(display).await,
    }
}

/// The Wayland backend, behind the `wayland` feature (see docs/RUST.md).
#[cfg(feature = "wayland")]
async fn connect_wayland_backend() -> Result<Arc<dyn DesktopBackend>> {
    let backend = connect_on_thread("wayland-connect", || {
        os_backend::wayland::WaylandBackend::connect().map_err(|error| {
            anyhow!(
                "could not connect to the Wayland session: {error}. Check that you are \
                 logged into a GNOME Wayland session, then try again."
            )
        })
    })
    .await?;
    Ok(Arc::new(backend))
}

/// Without the feature there is no Wayland backend at all. Say so plainly
/// and name the command that builds one; never fall back to X11 on a Wayland
/// session, because Xwayland would only show some windows.
#[cfg(not(feature = "wayland"))]
async fn connect_wayland_backend() -> Result<Arc<dyn DesktopBackend>> {
    anyhow::bail!(
        "WAYLAND_DISPLAY is set, so this would use the Wayland backend, but \
         this build of agent has no Wayland backend compiled in. Build it \
         with `just agent-wayland` (or `cargo build -p mcp-cli --features mcp-cli/wayland`), \
         or unset WAYLAND_DISPLAY to use X11."
    )
}

async fn connect_x11_backend(display: Option<&str>) -> Result<Arc<dyn DesktopBackend>> {
    let display = display.map(str::to_owned);
    let backend = connect_on_thread("x11-connect", move || {
        X11Backend::connect(display.as_deref()).map_err(|error| match &display {
            Some(display) => anyhow!(
                "could not connect to display {display}: {error}. Check that the display \
                 exists and serves X11, then pass a working --display or drop it."
            ),
            None => anyhow!(
                "could not connect to an X11 session: {error}. Start an X11 session, set \
                 DISPLAY, or pass --display :N."
            ),
        })
    })
    .await?;
    Ok(Arc::new(backend))
}

/// Runs a blocking connect on a plain thread and awaits its result.
///
/// The connect must not run on the caller: `WaylandBackend::connect` waits
/// on the portal consent dialog, which can take minutes, and a tokio worker
/// blocked that long freezes every task scheduled on it. A plain thread
/// rather than `spawn_blocking`, because dropping a runtime waits for its
/// running blocking tasks: the service has to be able to exit while a
/// consent dialog is still open.
async fn connect_on_thread<T>(
    name: &'static str,
    connect: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T>
where
    T: Send + 'static,
{
    let (sender, receiver) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            let _ = sender.send(connect());
        })
        .map_err(|error| anyhow!("could not start the {name} thread: {error}"))?;
    receiver
        .await
        .map_err(|_| anyhow!("the {name} thread ended without reporting"))?
}

/// Reads the config and turns a problem into a sentence with a next step.
pub fn load_config(path: &Path) -> Result<Config> {
    Config::load(path).map_err(|error| {
        anyhow!(
            "{error}. Check {} against config.example.toml, then try again.",
            path.display()
        )
    })
}

/// Logs to stderr. RUST_LOG wins; without it, -v means info and nothing else
/// is logged.
pub fn init_logging(verbose: bool) {
    let filter = match std::env::var("RUST_LOG") {
        Ok(filter) => EnvFilter::new(filter),
        Err(_) if verbose => EnvFilter::new("info"),
        Err(_) => return,
    };
    tracing_subscriber::fmt().with_env_filter(filter).init();
}
