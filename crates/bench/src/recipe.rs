//! Convert a passing trace into the JSON recipe consumed by `bench run`.

use std::{fs, path::Path};

use anyhow::{Context, Result};
use core_engine::replay::Recipe;

pub(crate) fn command(trace: &Path, out: &Path) -> Result<()> {
    let recipe = Recipe::from_trace(trace).map_err(|error| {
        anyhow::anyhow!("could not build recipe from {}: {error}", trace.display())
    })?;
    if let Some(parent) = out.parent().filter(|path| !path.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .with_context(|| format!("could not create {}", parent.display()))?;
    }
    let json = serde_json::to_vec_pretty(&recipe)
        .map_err(|error| anyhow::anyhow!("could not encode the recipe: {error}"))?;
    fs::write(out, json).with_context(|| format!("could not write {}", out.display()))?;
    eprintln!("recipe written to {}", out.display());
    Ok(())
}
