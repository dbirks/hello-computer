//! Saved stretches of steps the planner may call by name. A recipe helps
//! only when the same task comes again; a tool helps whenever the same
//! stretch of steps comes again inside any task. The planner sees one line
//! per tool and may answer `use_tool`; the replay policy fills the steps
//! and runs them as a recipe.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{
    check,
    recipe::{Recipe, RecipeStep},
};

/// One value a tool takes. In the target and the text of a step,
/// `{name}` stands for the value; `example` shows the planner what a good
/// answer looks like.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolValue {
    pub name: String,
    pub example: String,
}

/// One saved stretch of steps, called by name. The steps are ordinary
/// recipe steps; a `{name}` in a target or a text stands for the value
/// `name`, so the same stretch serves every song, every product.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub name: String,
    /// What the whole stretch does, in one line for the planner.
    pub what: String,
    pub values: Vec<ToolValue>,
    pub steps: Vec<RecipeStep>,
}

/// The tools of one run: one file per scenario, loaded like a recipe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolLibrary {
    pub tools: Vec<Tool>,
}

/// The longest a filled value may be, in characters. A longer text is
/// refused rather than clipped: a clipped song name would search for the
/// wrong song and the stretch would run into the wrong place.
const VALUE_LIMIT: usize = 200;

impl ToolLibrary {
    /// Reads a library from its JSON text and validates it. A file that
    /// does not parse or does not validate is refused with one reason.
    pub fn parse(text: &str) -> Result<Self, String> {
        let library: Self = serde_json::from_str(text)
            .map_err(|error| format!("could not parse the tool library: {error}"))?;
        library.validate()?;
        Ok(library)
    }

    /// The tool of this name, when the library holds one.
    #[must_use]
    pub fn tool(&self, name: &str) -> Option<&Tool> {
        self.tools.iter().find(|tool| tool.name == name)
    }

    /// The one check of a whole library: no two tools may share a name,
    /// and every tool must stand on its own.
    pub fn validate(&self) -> Result<(), String> {
        let mut seen: Vec<&str> = Vec::new();
        for tool in &self.tools {
            if seen.contains(&tool.name.as_str()) {
                return Err(format!("two tools share the name {}", tool.name));
            }
            seen.push(&tool.name);
            tool.validate()?;
        }
        Ok(())
    }

    /// The system-prompt section that lists the tools: one line per tool,
    /// `name(value, value): what`, and the three sentences that say when
    /// and how to call one. The text depends on the library alone, so the
    /// same library always builds the same section and the cached prompt
    /// prefix stays valid.
    #[must_use]
    pub fn prompt_section(&self) -> String {
        let mut text = String::from("Saved stretches of steps, which you may call as a whole:\n");
        for tool in &self.tools {
            let values: Vec<&str> = tool
                .values
                .iter()
                .map(|value| value.name.as_str())
                .collect();
            text.push_str(&format!(
                "{}({}): {}\n",
                tool.name,
                values.join(", "),
                tool.what
            ));
        }
        text.push_str("Use a tool when its whole stretch is what comes next. ");
        text.push_str(
            "Answer with action use_tool, the tool's name as target and the values as text, \
             one per line, value=... ",
        );
        text.push_str("When none fits exactly, act as usual.");
        text
    }
}

impl Tool {
    /// The one check of a single tool: the name, the number of steps, the
    /// risk of every step, and the two sides of every placeholder.
    pub fn validate(&self) -> Result<(), String> {
        if !valid_name(&self.name) {
            return Err(format!(
                "tool name {:?} must be lowercase letters and underscores only",
                self.name
            ));
        }
        if self.steps.len() < 2 {
            return Err(format!(
                "tool {} has {} steps; a stretch needs at least 2",
                self.name,
                self.steps.len()
            ));
        }
        if self.steps.len() > 12 {
            return Err(format!(
                "tool {} has {} steps; a stretch may hold at most 12",
                self.name,
                self.steps.len()
            ));
        }
        // The recipe hands such a step to the planner in the same turn. As
        // the first one it would make the planner call the tool for ever.
        if !check::checkable(&self.steps[0]) {
            return Err(format!(
                "tool {} starts with a step that names no place on the screen",
                self.name
            ));
        }
        let value_names: BTreeMap<&str, &ToolValue> = self
            .values
            .iter()
            .map(|value| (value.name.as_str(), value))
            .collect();
        if value_names.len() != self.values.len() {
            return Err(format!(
                "tool {} lists two values under one name",
                self.name
            ));
        }
        for value in value_names.keys() {
            if !valid_name(value) {
                return Err(format!(
                    "tool {} has the value name {:?}; it must be lowercase letters and underscores only",
                    self.name, value
                ));
            }
        }
        // Every step must be a safe recipe step, and the placeholders of
        // all steps together must be exactly the values of the tool.
        let mut used: BTreeSet<String> = BTreeSet::new();
        let steps = self.steps.clone();
        let recipe = Recipe {
            goal: String::new(),
            steps,
        };
        recipe
            .validate()
            .map_err(|error| format!("tool {}: {error}", self.name))?;
        for step in &self.steps {
            if step.risky || step.deterministic_risky() {
                return Err(format!(
                    "tool {} holds a risky step on \"{}\"; a tool may never carry one",
                    self.name, step.target
                ));
            }
            // The target changes with the values, so a picture saved for
            // the saved target cannot find it again.
            // A text that changes is no reason: the field stays the same.
            if step.target.contains('{') && step.picture.is_some() {
                return Err(format!(
                    "tool {} holds a step whose target carries a placeholder and a picture; \
                     the picture was cut for the saved target, not for a filled one",
                    self.name
                ));
            }
            for name in placeholders(&step.target)
                .into_iter()
                .chain(placeholders(&step.action.text))
            {
                if !value_names.contains_key(name.as_str()) {
                    return Err(format!(
                        "tool {} uses the placeholder {{{name}}} without a value",
                        self.name
                    ));
                }
                used.insert(name);
            }
        }
        for value in &self.values {
            if !used.contains(value.name.as_str()) {
                return Err(format!(
                    "tool {} lists the value {} but no step uses it",
                    self.name, value.name
                ));
            }
        }
        Ok(())
    }

    /// Builds the steps of this tool for one call. Every value must be
    /// given, none may be unknown, and none may be empty or longer than
    /// [`VALUE_LIMIT`] characters. Each `{name}` in a target and in a text
    /// stands for the value `name`.
    pub fn fill(&self, values: &BTreeMap<String, String>) -> Result<Vec<RecipeStep>, String> {
        for value in &self.values {
            let given = values.get(&value.name).ok_or_else(|| {
                format!("the value {} of tool {} is missing", value.name, self.name)
            })?;
            if given.is_empty() {
                return Err(format!(
                    "the value {} of tool {} is empty",
                    value.name, self.name
                ));
            }
            if given.chars().count() > VALUE_LIMIT {
                return Err(format!(
                    "the value {} of tool {} is longer than {VALUE_LIMIT} characters",
                    value.name, self.name
                ));
            }
        }
        let known: BTreeMap<&str, &str> = self
            .values
            .iter()
            .map(|value| {
                (
                    value.name.as_str(),
                    values
                        .get(&value.name)
                        .map(String::as_str)
                        .unwrap_or_default(),
                )
            })
            .collect();
        for name in values.keys() {
            if !known.contains_key(name.as_str()) {
                return Err(format!("tool {} does not know the value {name}", self.name));
            }
        }
        let mut filled: Vec<RecipeStep> = Vec::with_capacity(self.steps.len());
        for step in &self.steps {
            let mut next = step.clone();
            next.target = fill_text(&next.target, &known);
            next.action.text = fill_text(&next.action.text, &known);
            let leftover = placeholders(&next.target)
                .into_iter()
                .chain(placeholders(&next.action.text))
                .count();
            if leftover > 0 {
                return Err(format!(
                    "tool {} still holds a placeholder after filling",
                    self.name
                ));
            }
            // A value can turn a harmless click into "Send". Such a step goes
            // back to the planner, which would call the same tool again.
            if next.deterministic_risky() {
                return Err(format!(
                    "tool {} may not do \"{}\"; do that step yourself",
                    self.name, next.target
                ));
            }
            filled.push(next);
        }
        Ok(filled)
    }
}

/// Replaces every `{name}` of `known` with its value.
fn fill_text(text: &str, known: &BTreeMap<&str, &str>) -> String {
    let mut result = text.to_owned();
    for (name, value) in known {
        result = result.replace(&format!("{{{name}}}"), value);
    }
    result
}

/// The names between the braces of `text`, in order of appearance, with
/// duplicates. Anything between a `{` and the next `}` counts, so a
/// malformed placeholder is caught by the value check rather than hidden.
fn placeholders(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        let Some(end) = rest[start..].find('}') else {
            break;
        };
        names.push(rest[start + 1..start + end].to_owned());
        rest = &rest[start + end + 1..];
    }
    names
}

/// A name the placeholder syntax can carry: one or more lowercase letters
/// and underscores. The same class serves tool names and value names, so
/// every `{name}` placeholder names a value the tool really lists.
fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool() -> Tool {
        Tool {
            name: "search_song".into(),
            what: "search a song and open its row".into(),
            values: vec![ToolValue {
                name: "song".into(),
                example: "Bohemian Rhapsody".into(),
            }],
            steps: vec![
                RecipeStep::new(
                    super::super::recipe::RecipeAction::new("fill"),
                    "Search songs field",
                    false,
                ),
                RecipeStep::new(
                    super::super::recipe::RecipeAction::new("click"),
                    "Row {song}",
                    false,
                ),
            ],
        }
    }

    #[test]
    fn fill_puts_the_value_into_target_and_text() {
        let mut tool = tool();
        tool.steps[0].action.text = "{song}".into();
        let mut values = BTreeMap::new();
        values.insert("song".to_owned(), "Bohemian Rhapsody".to_owned());
        let steps = tool.fill(&values).unwrap();
        assert_eq!(steps[0].action.text, "Bohemian Rhapsody");
        assert_eq!(steps[1].target, "Row Bohemian Rhapsody");
    }

    #[test]
    fn fill_refuses_missing_unknown_empty_and_long_values() {
        let tool = tool();
        let mut values = BTreeMap::new();
        assert!(tool.fill(&values).is_err());
        values.insert("song".to_owned(), "x".into());
        values.insert("other".to_owned(), "y".into());
        assert!(tool.fill(&values).is_err());
        values.remove("other");
        values.insert("song".to_owned(), String::new());
        assert!(tool.fill(&values).is_err());
        values.insert("song".to_owned(), "a".repeat(201));
        assert!(tool.fill(&values).is_err());
        values.insert("song".to_owned(), "a".repeat(200));
        assert!(tool.fill(&values).is_ok());
    }
}
