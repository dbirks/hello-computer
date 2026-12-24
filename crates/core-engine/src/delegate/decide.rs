//! One batched Valen request for the current subgoal.

use std::sync::Arc;

use agent_types::{DecisionRequest, ModelError, Question, QuestionKind};

use crate::policy::{StepContext, action_point};

use super::state::{Choice, ContractState};

#[derive(Debug, Clone)]
pub(crate) struct ChoiceSpec {
    pub choice: Choice,
    pub key: String,
    pub description: String,
    pub target: String,
    pub v_name: String,
    pub w_name: String,
    pub uses_point: bool,
}

#[derive(Debug)]
pub(crate) struct Check {
    pub request: DecisionRequest,
    pub choices: Vec<ChoiceSpec>,
}

/// Builds the fresh-screenshot request. Numeric option names are the
/// contract's original indices, so v<i> and w<i> always refer to the same
/// action even after earlier actions have been marked done.
pub(crate) fn request(ctx: &StepContext<'_>, state: &ContractState) -> Result<Check, ModelError> {
    let subgoal = state
        .current_subgoal()
        .ok_or_else(|| ModelError::BadResponse("delegation has no current subgoal".into()))?;
    let mut choices = state
        .remaining()
        .into_iter()
        .map(|index| {
            let action = &subgoal.actions[index];
            ChoiceSpec {
                choice: Choice::Action(index),
                key: index.to_string(),
                description: action.description(),
                target: action.target.clone(),
                v_name: format!("v{index}"),
                w_name: format!("w{index}"),
                uses_point: action_point(&action.action).is_some(),
            }
        })
        .collect::<Vec<_>>();
    choices.push(ChoiceSpec {
        choice: Choice::ClosePopup,
        key: "close_popup".into(),
        description: "close or dismiss what covers the page".into(),
        target: "popup close control".into(),
        v_name: "v_close_popup".into(),
        w_name: "w_close_popup".into(),
        uses_point: true,
    });
    choices.push(ChoiceSpec {
        choice: Choice::None,
        key: "none".into(),
        description: "none of these can be done on this screen".into(),
        target: String::new(),
        v_name: String::new(),
        w_name: String::new(),
        uses_point: false,
    });

    let done = state.done_descriptions();
    let done = if done.is_empty() {
        "none yet".to_owned()
    } else {
        done.join("; ")
    };
    let window = ctx
        .window
        .map(|window| window.title.as_str())
        .unwrap_or("unknown");
    let state_text = format!(
        "Goal: {}\nWindow: {}\nObjective: {}\nDone when: {}\nActions done: {}",
        ctx.goal, window, subgoal.objective, subgoal.done_when, done
    );
    let mut questions = vec![Question {
        name: "done".into(),
        instructions: format!("Is this visible on the screen now: {}?", subgoal.done_when),
        kind: QuestionKind::YesNo {
            when_true: Some("The completion condition is visible.".into()),
            when_false: Some("The completion condition is not visible.".into()),
        },
    }];
    questions.push(Question {
        name: "next".into(),
        instructions: "Which option can be done next on this screen?".into(),
        kind: QuestionKind::Choice {
            options: choices
                .iter()
                .map(|choice| (choice.key.clone(), choice.description.clone()))
                .collect(),
        },
    });
    for choice in &choices {
        if choice.choice == Choice::None {
            continue;
        }
        questions.push(Question {
            name: choice.v_name.clone(),
            instructions: format!(
                "Can this option be done right now, without scrolling or opening anything first: {}?",
                choice.description
            ),
            kind: QuestionKind::YesNo {
                when_true: Some("It can be done now.".into()),
                when_false: Some("It cannot be done now.".into()),
            },
        });
        if choice.uses_point {
            questions.push(Question {
                name: choice.w_name.clone(),
                instructions: format!("Locate \"{}\" on the screen.", choice.target),
                kind: QuestionKind::Locate,
            });
        }
    }
    Ok(Check {
        request: DecisionRequest {
            image: Arc::clone(&ctx.frame.image),
            state: state_text,
            questions,
        },
        choices,
    })
}
