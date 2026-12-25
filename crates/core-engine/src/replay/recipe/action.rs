//! Conversion between trace actions and coordinate-free recipe actions.

use agent_types::{Action, MouseButton, NormPoint};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeAction {
    #[serde(alias = "action")]
    pub kind: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub replace: bool,
    #[serde(default)]
    pub submit: bool,
    #[serde(default)]
    pub amount: i32,
    #[serde(default, alias = "combo", alias = "key")]
    pub keys: String,
}

impl Default for RecipeAction {
    fn default() -> Self {
        Self::new("click")
    }
}

impl From<&str> for RecipeAction {
    fn from(kind: &str) -> Self {
        Self::new(kind)
    }
}

impl From<String> for RecipeAction {
    fn from(kind: String) -> Self {
        Self::new(kind)
    }
}

impl RecipeAction {
    #[must_use]
    pub fn new(kind: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            text: String::new(),
            replace: false,
            submit: false,
            amount: 0,
            keys: String::new(),
        }
    }

    #[must_use]
    pub fn uses_point(&self) -> bool {
        // Typing at the cursor needs no located point, like a key press.
        !matches!(self.kind.as_str(), "key" | "press" | "type_at_cursor")
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        match self.kind.as_str() {
            "click" | "double_click" | "right_click" | "middle_click" | "hover" => Ok(()),
            "type" | "fill" => {
                if self.text.trim().is_empty() && !self.replace {
                    Err("a fill needs text or replace".into())
                } else {
                    Ok(())
                }
            }
            "type_at_cursor" => {
                if self.text.trim().is_empty() {
                    Err("typing at the cursor needs text".into())
                } else {
                    Ok(())
                }
            }
            "key" | "press" => {
                if self.keys.trim().is_empty() {
                    Err("a key action needs keys".into())
                } else {
                    self.keys
                        .parse::<agent_types::KeyCombo>()
                        .map(|_| ())
                        .map_err(|error| format!("invalid keys: {error}"))
                }
            }
            "scroll_down" | "scroll_up" | "scroll_left" | "scroll_right" => Ok(()),
            _ => Err(format!("unknown action kind {:?}", self.kind)),
        }
    }

    pub(crate) fn from_action(action: &Action) -> Option<Self> {
        let result = match action {
            Action::Click { button, count, .. } => {
                let kind = match (button, count) {
                    (MouseButton::Left, 2) => "double_click",
                    (MouseButton::Left, _) => "click",
                    (MouseButton::Right, _) => "right_click",
                    (MouseButton::Middle, _) => "middle_click",
                };
                let mut action = Self::new(kind);
                if !matches!(
                    (button, count),
                    (MouseButton::Left, 1 | 2) | (MouseButton::Right, 1) | (MouseButton::Middle, 1)
                ) {
                    action.amount = i32::from(*count);
                }
                action
            }
            Action::Hover { .. } => Self::new("hover"),
            // Typing at the cursor keeps its own kind: "type" and "fill"
            // both click a field first, which would put the text in the
            // wrong place of a document.
            Action::Type { text } => Self {
                text: text.clone(),
                ..Self::new("type_at_cursor")
            },
            Action::Fill {
                text,
                replace,
                submit,
                ..
            } => Self {
                text: text.clone(),
                replace: *replace,
                submit: *submit,
                ..Self::new("fill")
            },
            Action::Press { combo } => Self {
                keys: combo.to_string(),
                ..Self::new("key")
            },
            Action::Scroll { dx, dy, .. } => {
                let (kind, amount) = if *dy != 0 && *dx == 0 {
                    (if *dy < 0 { "scroll_up" } else { "scroll_down" }, *dy)
                } else if *dx != 0 && *dy == 0 {
                    (
                        if *dx < 0 {
                            "scroll_left"
                        } else {
                            "scroll_right"
                        },
                        *dx,
                    )
                } else {
                    return None;
                };
                Self {
                    amount: amount.unsigned_abs().min(i32::MAX as u32) as i32,
                    ..Self::new(kind)
                }
            }
            Action::Wait { .. } => return None,
        };
        result.validate().ok()?;
        Some(result)
    }

    pub(crate) fn to_action(&self, point: Option<NormPoint>) -> Result<Action, String> {
        if matches!(self.kind.as_str(), "key" | "press") {
            let combo = self
                .keys
                .parse()
                .map_err(|error| format!("invalid keys: {error}"))?;
            return Ok(Action::Press { combo });
        }
        if self.kind == "type_at_cursor" {
            // Typing at the cursor never clicks a field, so it needs no
            // located point.
            return Ok(Action::Type {
                text: self.text.clone(),
            });
        }
        let at = point.ok_or_else(|| format!("{} needs a located point", self.kind))?;
        Ok(match self.kind.as_str() {
            "click" => Action::Click {
                at,
                button: MouseButton::Left,
                count: click_count(self.amount),
            },
            "double_click" => Action::Click {
                at,
                button: MouseButton::Left,
                count: 2,
            },
            "right_click" => Action::Click {
                at,
                button: MouseButton::Right,
                count: click_count(self.amount),
            },
            "middle_click" => Action::Click {
                at,
                button: MouseButton::Middle,
                count: click_count(self.amount),
            },
            "hover" => Action::Hover { at },
            "type" | "fill" => Action::Fill {
                at,
                text: self.text.clone(),
                replace: self.replace,
                submit: self.submit,
            },
            "scroll_down" | "scroll_up" | "scroll_left" | "scroll_right" => {
                let amount = scroll_amount(self.amount);
                let (dx, dy) = match self.kind.as_str() {
                    "scroll_down" => (0, amount),
                    "scroll_up" => (0, -amount),
                    "scroll_left" => (-amount, 0),
                    _ => (amount, 0),
                };
                Action::Scroll { at, dx, dy }
            }
            _ => return Err(format!("unknown action kind {:?}", self.kind)),
        })
    }
}

fn click_count(amount: i32) -> u8 {
    if (1..=255).contains(&amount) {
        amount as u8
    } else {
        1
    }
}

fn scroll_amount(amount: i32) -> i32 {
    if (1..=15).contains(&amount) {
        amount
    } else {
        5
    }
}

#[cfg(test)]
mod tests {
    // Test fixtures use unwrap to keep conversion assertions readable.
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn typing_at_the_cursor_goes_there_and_back_without_a_point() {
        let action = RecipeAction::from_action(&Action::Type {
            text: "hello".into(),
        })
        .unwrap();
        assert_eq!(action.kind, "type_at_cursor");
        assert!(!action.uses_point());
        // No point is needed, and a point that is there is ignored.
        let back = action.to_action(None).unwrap();
        assert_eq!(
            back,
            Action::Type {
                text: "hello".into()
            }
        );
        assert_eq!(
            action.to_action(Some(NormPoint::new(0.5, 0.5))).unwrap(),
            back
        );
    }

    #[test]
    fn typing_at_the_cursor_survives_json() {
        let action = RecipeAction::from_action(&Action::Type {
            text: "hello".into(),
        })
        .unwrap();
        let json = serde_json::to_string(&action).unwrap();
        let parsed: RecipeAction = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, action);
        assert_eq!(
            parsed.to_action(None).unwrap(),
            Action::Type {
                text: "hello".into()
            }
        );
    }

    #[test]
    fn old_type_and_fill_steps_still_click_and_fill() {
        let at = NormPoint::new(0.5, 0.5);
        for kind in ["type", "fill"] {
            let action = RecipeAction {
                text: "hello".into(),
                ..RecipeAction::new(kind)
            };
            assert!(action.uses_point());
            assert_eq!(
                action.to_action(Some(at)).unwrap(),
                Action::Fill {
                    at,
                    text: "hello".into(),
                    replace: false,
                    submit: false,
                }
            );
        }
        // The old kinds keep their rule: text, or replace to clear.
        assert!(RecipeAction::new("type").validate().is_err());
        assert!(
            RecipeAction {
                replace: true,
                ..RecipeAction::new("type")
            }
            .validate()
            .is_ok()
        );
    }

    #[test]
    fn typing_at_the_cursor_needs_text() {
        assert!(RecipeAction::new("type_at_cursor").validate().is_err());
        assert!(
            RecipeAction {
                text: "hi".into(),
                ..RecipeAction::new("type_at_cursor")
            }
            .validate()
            .is_ok()
        );
    }
}
