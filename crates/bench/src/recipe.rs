//! Convert a passing trace into the JSON recipe consumed by `bench run`.
//! A trace whose run ended in a state other than done is refused.

use std::{fs, path::Path};

use anyhow::{Context, Result};
use core_engine::replay::{Recipe, recipe::write_new};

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
    // bench recipe may overwrite today, but the shared helper refuses an
    // existing file: the old one goes first.
    if out.exists() {
        fs::remove_file(out).with_context(|| format!("could not remove {}", out.display()))?;
    }
    write_new(out, &json).with_context(|| format!("could not write {}", out.display()))?;
    eprintln!("recipe written to {}", out.display());
    Ok(())
}
