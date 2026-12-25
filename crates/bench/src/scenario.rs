//! Scenario files and their validation rules.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const KNOWN_APPS: &[&str] = &["mail", "music", "news", "shop", "desktop"];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Confirm {
    #[default]
    Approve,
    Reject,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExpectedStatus {
    #[default]
    Done,
    NeedsUser,
    /// Any ending is fine; the checks do the real work. Useful when a refused
    /// destructive step leaves several reasonable wrap-ups.
    Any,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Equals,
    Contains,
    NotContains,
    Length,
    Exists,
    Absent,
    /// Passes when one item of the list at `pointer` satisfies every entry
    /// of the expected table, so the order of the list does not matter.
    HasItem,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub pointer: String,
    pub op: Op,
    #[serde(default)]
    pub value: Option<Value>,
}

impl Check {
    // Only the oracle tests build checks by hand; scenario files use TOML.
    #[cfg(test)]
    #[must_use]
    pub fn new(pointer: impl Into<String>, op: Op, value: Option<Value>) -> Self {
        Self {
            pointer: pointer.into(),
            op,
            value,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Interrupt {
    pub after_tick: u32,
    pub text: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub id: String,
    pub app: String,
    pub goal: String,
    #[serde(default)]
    pub max_ticks: Option<u32>,
    #[serde(default)]
    pub confirm: Confirm,
    #[serde(default = "empty_options")]
    pub options: Value,
    #[serde(default)]
    pub expect: ExpectedStatus,
    #[serde(default)]
    pub interrupts: Vec<Interrupt>,
    #[serde(default)]
    pub checks: Vec<Check>,
}

fn empty_options() -> Value {
    Value::Object(Default::default())
}

impl Scenario {
    /// Checks the fields which are not enforced by TOML deserialization.
    pub fn validate(&self) -> Result<()> {
        if self.id.trim().is_empty() {
            bail!("scenario id must not be empty");
        }
        if self.goal.trim().is_empty() {
            bail!("scenario {} has an empty goal", self.id);
        }
        if !KNOWN_APPS.contains(&self.app.as_str()) {
            bail!("scenario {} uses unknown app {:?}", self.id, self.app);
        }
        if self.max_ticks == Some(0) {
            bail!("scenario {} has max_ticks = 0", self.id);
        }
        for check in &self.checks {
            if !check.pointer.starts_with('/') {
                bail!(
                    "scenario {} check pointer must start with '/': {:?}",
                    self.id,
                    check.pointer
                );
            }
        }
        Ok(())
    }
}

/// Reads every TOML or JSON scenario below `dir`, in deterministic path order.
pub fn load_scenarios(dir: &Path) -> Result<Vec<Scenario>> {
    let mut files = Vec::new();
    collect_files(dir, &mut files)?;
    files.sort();
    let mut scenarios = Vec::new();
    for path in files {
        let text = fs::read_to_string(&path)
            .with_context(|| format!("could not read scenario {}", path.display()))?;
        let scenario: Scenario = if path.extension().is_some_and(|ext| ext == "json") {
            serde_json::from_str(&text).map_err(anyhow::Error::from)
        } else {
            toml::from_str(&text).map_err(anyhow::Error::from)
        }
        .with_context(|| format!("could not parse scenario {}", path.display()))?;
        scenarios.push(scenario);
    }
    validate_scenarios(&scenarios)?;
    Ok(scenarios)
}

fn collect_files(dir: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    let entries = fs::read_dir(dir)
        .with_context(|| format!("could not read scenario directory {}", dir.display()))?;
    for entry in entries {
        let entry = entry
            .with_context(|| format!("could not read scenario directory {}", dir.display()))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .with_context(|| format!("could not inspect {}", path.display()))?;
        if file_type.is_dir() {
            collect_files(&path, files)?;
        } else if file_type.is_file()
            && path
                .extension()
                .is_some_and(|ext| ext == "toml" || ext == "json")
        {
            files.push(path);
        }
    }
    Ok(())
}

pub fn validate_scenarios(scenarios: &[Scenario]) -> Result<()> {
    let mut ids = BTreeSet::new();
    for scenario in scenarios {
        scenario.validate()?;
        if !ids.insert(scenario.id.clone()) {
            bail!("duplicate scenario id {:?}", scenario.id);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
