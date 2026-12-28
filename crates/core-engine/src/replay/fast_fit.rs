//! The short change-only fit the replay policy starts with. The planner
//! answers with only the words that differ from the old goal. Everything
//! here is pure; `early` spawns the call around it.

use agent_types::ModelError;
use serde::Deserialize;
use serde_json::{Value, json};

use super::recipe::{Recipe, RecipeAction, RecipeStep};

/// At most this many clicks may be inserted, as in the full fit.
const MAX_INSERTED_CLICKS: usize = 4;

/// The prompt for the change-only answer: short, one line of compact JSON,
/// and the same safety rules as the full fit.
pub(crate) const FAST_FIT_PROMPT: &str = "You adapt a saved sequence of desktop actions to a new goal. \
Reply with one line of compact JSON shaped like \
{\"usable\":true,\"change\":[{\"step\":4,\"target\":\"...\",\"text\":\"...\"}],\"drop\":[3],\"insert\":[{\"before\":5,\"target\":\"...\"}]}. \
Step numbers are the old ones, from 1. A change gives the new target, and text only when the typed text changes; \
only type and fill steps carry text. Drop removes old steps. Insert adds a plain click before an old step. \
An unlisted step stays as it is. Inherit kind, replace, submit, amount, keys and risky from the old step; \
inserted clicks are never risky. At most four inserted clicks. \
If the new goal names a choice (such as colour, size, option or delivery) that no old step makes, \
it was preselected in the old run: insert a plain click for that choice immediately before the step that needs it. \
A search text names only the item itself, never a choice. \
It has no more words than the old search text: a long phrase finds nothing. Never invent coordinates or other details. \
If the old sequence cannot be used safely, set usable to false and leave change, drop and insert empty.";

/// Goals count as the same after trimming and collapsing white space.
pub(crate) fn same_goal(old: &str, new: &str) -> bool {
    let collapse = |goal: &str| goal.split_whitespace().collect::<Vec<_>>().join(" ");
    collapse(old) == collapse(new)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeEntry {
    step: usize,
    target: String,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InsertEntry {
    before: usize,
    target: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FitAnswer {
    usable: bool,
    #[serde(default)]
    change: Vec<ChangeEntry>,
    #[serde(default)]
    drop: Vec<usize>,
    #[serde(default)]
    insert: Vec<InsertEntry>,
}

/// Parses the planner's answer and applies it to `old`. `Ok(None)` means
/// the planner said the recipe does not fit; a broken answer is an error.
pub(crate) fn apply_changes(
    old: &Recipe,
    new_goal: &str,
    answer: &Value,
) -> Result<Option<Recipe>, ModelError> {
    let usable = answer
        .get("usable")
        .and_then(Value::as_bool)
        .ok_or_else(|| ModelError::BadResponse("the fit answer has no usable".into()))?;
    if !usable {
        return Ok(None);
    }
    let answer: FitAnswer = serde_json::from_value(answer.clone())
        .map_err(|error| ModelError::BadResponse(error.to_string()))?;
    if !answer.usable {
        return Ok(None);
    }
    build(old, new_goal, &answer).map(Some)
}

/// Whether the answer touches one of the first `executed` steps, which
/// already ran: such an answer conflicts with the work done so far.
pub(crate) fn conflicts(answer: &Value, executed: usize) -> Result<bool, ModelError> {
    let answer: FitAnswer = serde_json::from_value(answer.clone())
        .map_err(|error| ModelError::BadResponse(error.to_string()))?;
    let touched = |number: usize| number <= executed;
    Ok(answer.change.iter().any(|entry| touched(entry.step))
        || answer.drop.iter().any(|number| touched(*number))
        || answer.insert.iter().any(|entry| touched(entry.before)))
}

fn build(old: &Recipe, new_goal: &str, answer: &FitAnswer) -> Result<Recipe, ModelError> {
    let count = old.steps.len();
    let known = |number: usize| (1..=count).contains(&number);
    let numbers = answer
        .change
        .iter()
        .map(|entry| entry.step)
        .chain(answer.drop.iter().copied())
        .chain(answer.insert.iter().map(|entry| entry.before));
    if numbers.clone().any(|number| !known(number)) {
        return Err(ModelError::BadResponse(
            "fast fit referenced an unknown step".into(),
        ));
    }
    if answer.insert.len() > MAX_INSERTED_CLICKS {
        return Err(ModelError::BadResponse(
            "fast fit inserted more than four clicks".into(),
        ));
    }
    for entry in &answer.change {
        if answer.drop.contains(&entry.step) {
            return Err(ModelError::BadResponse(format!(
                "fast fit changed and dropped step {}",
                entry.step
            )));
        }
        if entry.text.is_some() && !types_text(&old.steps[entry.step - 1].action.kind) {
            return Err(ModelError::BadResponse(format!(
                "fast fit changed the text of step {}, which types nothing",
                entry.step
            )));
        }
    }
    let mut steps = Vec::new();
    for number in 1..=count {
        for entry in answer.insert.iter().filter(|entry| entry.before == number) {
            let click = RecipeStep::new(RecipeAction::new("click"), entry.target.clone(), false);
            steps.push(click);
        }
        if answer.drop.contains(&number) {
            continue;
        }
        let mut saved = old.steps[number - 1].clone();
        if let Some(entry) = answer.change.iter().find(|entry| entry.step == number) {
            if saved.target != entry.target {
                // The picture shows the old thing. With it the recipe would
                // click exactly what the new goal does not ask for.
                saved.picture = None;
            }
            saved.target = entry.target.clone();
            if let Some(text) = &entry.text {
                saved.action.text = text.clone();
            }
        }
        steps.push(saved);
    }
    let fitted = Recipe {
        goal: new_goal.to_owned(),
        steps,
    };
    fitted
        .validate()
        .map_err(|error| ModelError::BadResponse(format!("invalid fitted recipe: {error}")))?;
    Ok(fitted)
}

fn types_text(kind: &str) -> bool {
    matches!(kind, "type" | "fill" | "type_at_cursor")
}

pub(crate) fn fast_fit_schema() -> Value {
    let number = json!({ "type": "integer", "minimum": 1 });
    let text = json!({ "type": "string" });
    // A change or insert entry: only the named fields, never coordinates.
    let entry = |properties: Value, required: Value| {
        json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false
        })
    };
    json!({
        "type": "object",
        "properties": {
            "usable": { "type": "boolean" },
            "change": {
                "type": "array",
                "items": entry(
                    json!({"step": number.clone(), "target": text.clone(), "text": text.clone()}),
                    json!(["step", "target"]))
            },
            "drop": { "type": "array", "items": number.clone() },
            "insert": {
                "type": "array",
                "items": entry(
                    json!({"before": number, "target": text}),
                    json!(["before", "target"]))
            }
        },
        "required": ["usable"],
        "additionalProperties": false
    })
}

#[cfg(test)]
mod tests {
    // Test fixtures use unwrap to keep builder assertions readable.
    #![allow(clippy::unwrap_used)]

    use super::super::picture::StepPicture;
    use super::*;

    fn old_recipe() -> Recipe {
        let fill = RecipeAction {
            text: "old".into(),
            replace: true,
            amount: 7,
            keys: "ctrl+a".into(),
            ..RecipeAction::new("fill")
        };
        Recipe {
            goal: "old goal".into(),
            steps: vec![
                RecipeStep::new(RecipeAction::new("click"), "First button", false),
                RecipeStep::new(fill, "Old field", true),
            ],
        }
    }

    #[test]
    fn goals_match_when_only_white_space_differs() {
        assert!(same_goal(" send  the\treport ", "send the report"));
        assert!(!same_goal("send the report", "send the reports"));
    }

    #[test]
    fn a_change_keeps_everything_but_the_target_and_text() {
        let answer =
            json!({"usable": true, "change": [{"step": 2, "target": "New field", "text": "new"}]});
        let fitted = apply_changes(&old_recipe(), "new", &answer)
            .unwrap()
            .unwrap();
        assert_eq!(fitted.goal, "new");
        let step = &fitted.steps[1];
        assert_eq!(step.target, "New field");
        assert_eq!(step.action.kind, "fill");
        assert_eq!(step.action.text, "new");
        assert!(step.action.replace);
        assert_eq!(step.action.amount, 7);
        assert_eq!(step.action.keys, "ctrl+a");
        assert!(step.risky);
    }

    #[test]
    fn a_step_with_a_new_target_loses_the_picture_of_the_old_one() {
        let picture = StepPicture {
            width: 1,
            height: 1,
            click_x: 0,
            click_y: 0,
            rows: vec!["00".into()],
            screen_width: 1280,
            screen_height: 800,
        };
        let mut old = old_recipe();
        for step in &mut old.steps {
            step.picture = Some(picture.clone());
        }
        let answer = json!({"usable": true, "change": [{"step": 1, "target": "Citrus colour"}]});
        let fitted = apply_changes(&old, "new goal", &answer).unwrap().unwrap();
        assert_eq!(fitted.steps[0].picture, None);
        assert!(fitted.steps[1..].iter().all(|step| step.picture.is_some()));
        // The same target with another text keeps it: the field is the same.
        let same = json!({"usable": true, "change": [{"step": 1, "target": old.steps[0].target}]});
        let fitted = apply_changes(&old, "new goal", &same).unwrap().unwrap();
        assert!(fitted.steps[0].picture.is_some());
    }

    #[test]
    fn a_drop_removes_and_an_insert_adds_a_plain_click() {
        let drop = json!({"usable": true, "drop": [1]});
        let dropped = apply_changes(&old_recipe(), "new", &drop).unwrap().unwrap();
        assert_eq!(dropped.steps[0].target, "Old field");
        let insert = json!({"usable": true, "insert": [{"before": 2, "target": "Choice option"}]});
        let added = apply_changes(&old_recipe(), "new", &insert)
            .unwrap()
            .unwrap();
        let click = &added.steps[1];
        assert_eq!(click.action.kind, "click");
        assert!(click.action.text.is_empty());
        assert!(!click.risky);
        assert_eq!(click.target, "Choice option");
    }

    #[test]
    fn invalid_answers_are_rejected_and_conflicts_are_found() {
        let cases = [
            json!({"usable": true, "change": [{"step": 3, "target": "Gone"}]}),
            json!({"usable": true, "drop": [0]}),
            json!({"usable": true, "insert": [{"before": 9, "target": "Gone"}]}),
            json!({"usable": true, "change": [{"step": 1, "target": "New"}], "drop": [1]}),
            // A click types nothing, so its text cannot change.
            json!({"usable": true, "change": [{"step": 1, "target": "New", "text": "typed"}]}),
            json!({"usable": true, "insert": (0..5)
                .map(|index| json!({"before": 1, "target": format!("Choice {index}")}))
                .collect::<Vec<_>>()}),
            json!({}),
            json!({"usable": true, "extra": 1}),
            json!({"usable": false}),
        ];
        for case in &cases {
            let applied = apply_changes(&old_recipe(), "new", case);
            if case["usable"] == json!(false) {
                assert!(applied.unwrap().is_none(), "{case}");
            } else {
                assert!(applied.is_err(), "{case}");
            }
        }
        let change = json!({"usable": true, "change": [{"step": 1, "target": "New"}]});
        let insert = json!({"usable": true, "insert": [{"before": 2, "target": "C"}]});
        assert!(conflicts(&json!({"usable": true, "drop": [1]}), 1).unwrap());
        assert!(conflicts(&change, 1).unwrap());
        assert!(!conflicts(&insert, 1).unwrap());
    }

    #[test]
    fn the_prompt_and_schema_carry_the_short_contract() {
        assert!(FAST_FIT_PROMPT.contains("one line of compact JSON"));
        // The lint that guards the built-in prompts rejects bracketed string arrays.
        assert!(!FAST_FIT_PROMPT.contains("[\""));
        let item = &fast_fit_schema()["properties"]["change"]["items"];
        assert_eq!(item["required"], json!(["step", "target"]));
        assert!(item["properties"].get("x").is_none());
    }
}
