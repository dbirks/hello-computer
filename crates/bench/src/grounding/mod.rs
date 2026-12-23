//! Offline grounding evaluation.

mod annotate;
mod chat;
mod data;
mod image;
mod model;
mod report;
mod score;
mod valen;

use std::path::PathBuf;

use anyhow::{Context, Result, bail};

#[derive(Clone, Copy, Debug)]
pub(crate) enum Backend {
    Chat,
    Valen,
}

#[derive(Debug)]
pub(crate) struct RunOptions {
    pub data: PathBuf,
    pub backend: Backend,
    pub model: String,
    pub sample: usize,
    pub seed: u64,
    pub batch: usize,
    pub concurrency: usize,
    pub config: PathBuf,
    pub out: PathBuf,
}

pub(crate) async fn run(options: RunOptions) -> Result<()> {
    if options.sample == 0 {
        bail!("--sample must be greater than zero");
    }
    if options.batch == 0 {
        bail!("--batch must be greater than zero");
    }
    if options.concurrency == 0 {
        bail!("--concurrency must be greater than zero");
    }
    if options.model.trim().is_empty() {
        bail!("--model must not be empty");
    }
    let dataset = data::Dataset::load(&options.data).context("could not load grounding data")?;
    let selected = dataset.sample(options.sample, options.seed);
    if selected.is_empty() {
        bail!("the grounding data has no targets");
    }
    let config = agent_types::config::Config::load(&options.config)
        .map_err(|error| anyhow::anyhow!("could not load config: {error}"))?;
    let grounder = model::Grounder::new(options.backend, &config, &options.model)?;
    let result = score::execute(score::ExecuteOptions {
        data_root: &options.data,
        dataset: &dataset,
        selected,
        batch_size: options.batch,
        concurrency: options.concurrency,
        grounder,
        model: &options.model,
        seed: options.seed,
        requested: options.sample,
    })
    .await?;
    let encoded = serde_json::to_string_pretty(&result)?;
    if let Some(parent) = options.out.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("could not create {}", parent.display()))?;
    }
    std::fs::write(&options.out, encoded + "\n")
        .with_context(|| format!("could not write {}", options.out.display()))?;
    print!("{}", report::markdown(std::slice::from_ref(&result)));
    Ok(())
}

pub(crate) fn print_table(files: &[PathBuf]) -> Result<()> {
    if files.is_empty() {
        bail!("table requires at least one JSON result");
    }
    let mut results = Vec::new();
    for path in files {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("could not read {}", path.display()))?;
        let result: report::Report = serde_json::from_str(&text)
            .with_context(|| format!("could not parse {}", path.display()))?;
        results.push(result);
    }
    print!("{}", report::markdown(&results));
    Ok(())
}
