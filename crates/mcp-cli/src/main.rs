//! See docs/ARCHITECTURE.md.

mod cli;

use clap::Parser;

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let cli = cli::Cli::parse();
    cli::init_logging(cli.verbose);
    match cli::dispatch(cli).await {
        Ok(code) => std::process::ExitCode::from(code),
        Err(error) => {
            // anyhow prints the whole chain, so each context reads as one sentence.
            eprintln!("agent: {error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}
