//! State retained between engine steps while a loop is running.

use agent_types::{Action, MouseButton, NormPoint};
use serde::Deserialize;

use crate::safety::is_risky;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Field {
    pub field: String,
    pub text: String,
}

impl Field {
    /// Valen responds better when the noun makes the control explicit.
    pub(crate) fn decision_name(&self) -> String {
        let has_descriptor = self
            .field
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| {
                ["field", "box", "area", "input"]
                    .iter()
                    .any(|descriptor| word.eq_ignore_ascii_case(descriptor))
            });
        if has_descriptor {
            self.field.clone()
        } else {
            format!("{} field", self.field)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Direction {
    Down,
    Up,
}

#[derive(Debug, Clone)]
pub(crate) struct FillLoop {
    pub fields: Vec<Field>,
    pub index: usize,
    pub filled: usize,
    pub skipped: usize,
    pub scrolls: u32,
    /// The last field actually filled, checked again on the next field's
    /// fresh screenshot.
    pub previous: Option<Field>,
}

#[derive(Debug, Clone)]
pub(crate) struct ScrollLoop {
    pub target: String,
    pub direction: Direction,
    pub then_click: bool,
    pub scrolls: u32,
}

#[derive(Debug, Clone)]
pub(crate) enum LoopKind {
    FillForm(FillLoop),
    ScrollTo(ScrollLoop),
}

#[derive(Debug, Clone)]
pub(crate) struct LoopState {
    pub kind: LoopKind,
    /// The planner marked the whole loop risky. It is never executed by the
    /// loop; the planner gets another chance to make a normal risky action.
    pub planned_risky: bool,
    /// The previous engine action was produced by this loop and still needs
    /// its change check on the next fresh screenshot.
    pub awaiting_action: bool,
    /// A zero-duration wait is used only to advance past an already-correct
    /// field without pretending that a fill happened.
    pub internal_wait: bool,
    /// The current field's fill action is awaiting its fresh-screen check.
    /// Count it only after that check proves the action changed something.
    pub pending_fill: bool,
    /// The final click is counted only after its fresh-screen change check.
    pub pending_click: bool,
}

impl LoopState {
    pub(crate) fn fill(fields: Vec<Field>, planned_risky: bool) -> Self {
        Self {
            kind: LoopKind::FillForm(FillLoop {
                fields,
                index: 0,
                filled: 0,
                skipped: 0,
                scrolls: 0,
                previous: None,
            }),
            planned_risky,
            awaiting_action: false,
            internal_wait: false,
            pending_fill: false,
            pending_click: false,
        }
    }

    pub(crate) fn scroll(
        target: String,
        direction: Direction,
        then_click: bool,
        planned_risky: bool,
    ) -> Self {
        Self {
            kind: LoopKind::ScrollTo(ScrollLoop {
                target,
                direction,
                then_click,
                scrolls: 0,
            }),
            planned_risky,
            awaiting_action: false,
            internal_wait: false,
            pending_fill: false,
            pending_click: false,
        }
    }

    /// Filling clicks its field before typing and scroll_to may click its
    /// target. Check that click with the same deterministic safety gate as
    /// direct actions; a loop never submits a form.
    pub(crate) fn deterministic_risky(&self) -> bool {
        match &self.kind {
            LoopKind::FillForm(fill) => fill.fields.get(fill.index).is_some_and(field_risky),
            LoopKind::ScrollTo(scroll) => risky_target(&scroll.target),
        }
    }
}

impl LoopKind {
    pub(crate) fn action_name(&self) -> &'static str {
        match self {
            LoopKind::FillForm(_) => "fill_form",
            LoopKind::ScrollTo(_) => "scroll_to",
        }
    }

    pub(crate) fn summary(&self, detail: &str) -> String {
        match self {
            LoopKind::FillForm(fill) => format!(
                "Filled {} of {} fields; {detail}",
                fill.filled,
                fill.fields.len()
            ),
            LoopKind::ScrollTo(scroll) => {
                format!("Scroll loop for \"{}\": {detail}", scroll.target)
            }
        }
    }
}

pub(crate) fn field_risky(field: &Field) -> bool {
    risky_target(&field.field)
}

fn risky_target(target: &str) -> bool {
    is_risky(
        target,
        &Action::Click {
            at: NormPoint::new(0.5, 0.5),
            button: MouseButton::Left,
            count: 1,
        },
    )
}
