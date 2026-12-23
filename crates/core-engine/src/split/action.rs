//! The closed set of actions that the decider may select.

use agent_types::{Action, KeyCombo, ModelError, MouseButton, NormPoint};

use crate::policy::Step;

use super::plan::Waypoint;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActionChoice {
    Click,
    DoubleClick,
    RightClick,
    Hover,
    Type,
    Key,
    ScrollDown,
    ScrollUp,
    ScrollDownLittle,
    ScrollUpLittle,
    Wait,
    Escalate,
}

/// Notch counts for the decider's fixed scroll choices. Measured in the
/// sandbox: one notch moves about 120 pixels, so the little variants suit a
/// short list where five notches skip past the rows still being read.
const SCROLL_NOTCHES: i32 = 5;
const SCROLL_LITTLE_NOTCHES: i32 = 2;

impl ActionChoice {
    pub(crate) fn choices(waypoint: &Waypoint) -> Vec<Self> {
        let mut choices = vec![
            Self::Click,
            Self::DoubleClick,
            Self::RightClick,
            Self::Hover,
            Self::ScrollDown,
            Self::ScrollUp,
            Self::ScrollDownLittle,
            Self::ScrollUpLittle,
            Self::Wait,
        ];
        if waypoint.text.is_some() {
            choices.push(Self::Type);
        }
        if waypoint.key.is_some() {
            choices.push(Self::Key);
        }
        choices.push(Self::Escalate);
        choices
    }

    pub(crate) fn parse(name: &str) -> Option<Self> {
        match name {
            "click" => Some(Self::Click),
            "double_click" => Some(Self::DoubleClick),
            "right_click" => Some(Self::RightClick),
            "hover" => Some(Self::Hover),
            "type" => Some(Self::Type),
            "key" | "key_combo" => Some(Self::Key),
            "scroll_down" => Some(Self::ScrollDown),
            "scroll_up" => Some(Self::ScrollUp),
            "scroll_down_little" => Some(Self::ScrollDownLittle),
            "scroll_up_little" => Some(Self::ScrollUpLittle),
            "wait" => Some(Self::Wait),
            "escalate" => Some(Self::Escalate),
            _ => None,
        }
    }

    pub(crate) fn uses_point(self) -> bool {
        matches!(
            self,
            Self::Click
                | Self::DoubleClick
                | Self::RightClick
                | Self::Hover
                | Self::ScrollDown
                | Self::ScrollUp
                | Self::ScrollDownLittle
                | Self::ScrollUpLittle
        )
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Click => "click",
            Self::DoubleClick => "double_click",
            Self::RightClick => "right_click",
            Self::Hover => "hover",
            Self::Type => "type",
            Self::Key => "key",
            Self::ScrollDown => "scroll_down",
            Self::ScrollUp => "scroll_up",
            Self::ScrollDownLittle => "scroll_down_little",
            Self::ScrollUpLittle => "scroll_up_little",
            Self::Wait => "wait",
            Self::Escalate => "escalate",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Click => "left-click the located control",
            Self::DoubleClick => "double-click the located control",
            Self::RightClick => "right-click the located control",
            Self::Hover => "hover over the located control",
            Self::Type => "type the planner-provided text",
            Self::Key => "press the planner-provided key combination",
            Self::ScrollDown => "scroll down at the located point",
            Self::ScrollUp => "scroll up at the located point",
            Self::ScrollDownLittle => "scroll down a little at the located point, two notches",
            Self::ScrollUpLittle => "scroll up a little at the located point, two notches",
            Self::Wait => "wait briefly for the screen to settle",
            Self::Escalate => "ask the planner for help",
        }
    }

    pub(crate) fn options(waypoint: &Waypoint) -> Vec<(String, String)> {
        Self::choices(waypoint)
            .into_iter()
            .map(|choice| (choice.name().to_owned(), choice.description().to_owned()))
            .collect()
    }
}

pub(crate) fn make_step(
    choice: ActionChoice,
    waypoint: &Waypoint,
    point: NormPoint,
    risk: bool,
) -> Result<Step, ModelError> {
    let target = waypoint.target_hint.clone();
    let action = match choice {
        ActionChoice::Click => Action::Click {
            at: point,
            button: MouseButton::Left,
            count: 1,
        },
        ActionChoice::DoubleClick => Action::Click {
            at: point,
            button: MouseButton::Left,
            count: 2,
        },
        ActionChoice::RightClick => Action::Click {
            at: point,
            button: MouseButton::Right,
            count: 1,
        },
        ActionChoice::Hover => Action::Hover { at: point },
        ActionChoice::Type => {
            let text = waypoint.text.clone().ok_or_else(|| {
                ModelError::BadResponse("decider chose type without planner text".into())
            })?;
            Action::Type { text }
        }
        ActionChoice::Key => {
            let key = waypoint.key.clone().ok_or_else(|| {
                ModelError::BadResponse("decider chose key without planner key".into())
            })?;
            let combo = key
                .parse::<KeyCombo>()
                .map_err(|error| ModelError::BadResponse(format!("invalid key combo: {error}")))?;
            Action::Press { combo }
        }
        ActionChoice::ScrollDown => Action::Scroll {
            at: point,
            dx: 0,
            dy: SCROLL_NOTCHES,
        },
        ActionChoice::ScrollUp => Action::Scroll {
            at: point,
            dx: 0,
            dy: -SCROLL_NOTCHES,
        },
        ActionChoice::ScrollDownLittle => Action::Scroll {
            at: point,
            dx: 0,
            dy: SCROLL_LITTLE_NOTCHES,
        },
        ActionChoice::ScrollUpLittle => Action::Scroll {
            at: point,
            dx: 0,
            dy: -SCROLL_LITTLE_NOTCHES,
        },
        ActionChoice::Wait => Action::Wait { ms: 1000 },
        ActionChoice::Escalate => {
            return Err(ModelError::BadResponse(
                "escalate is handled before action construction".into(),
            ));
        }
    };
    Ok(Step::Act {
        action,
        target,
        note: None,
        risk,
    })
}
