//! Mutable progress within one planner contract.

use agent_types::{Action, ModelError, MouseButton, NormPoint};

use crate::policy::Step;

use super::contract::{Contract, Subgoal};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Choice {
    Action(usize),
    ClosePopup,
    None,
}

#[derive(Debug)]
struct SubgoalState {
    done: Vec<bool>,
    attempted: Vec<bool>,
    uses: Vec<usize>,
    close_attempted: bool,
    close_done: bool,
    actions_taken: usize,
}

/// The contract plus per-subgoal execution history. Attempted means executed,
/// not merely selected by Valen. Scroll options remain open for three uses.
#[derive(Debug)]
pub(crate) struct ContractState {
    contract: Contract,
    states: Vec<SubgoalState>,
    current: usize,
    scroll_limit: usize,
}

impl ContractState {
    pub(crate) fn new(contract: Contract, scroll_limit: usize) -> Self {
        let states = contract
            .subgoals
            .iter()
            .map(|subgoal| SubgoalState {
                done: vec![false; subgoal.actions.len()],
                attempted: vec![false; subgoal.actions.len()],
                uses: vec![0; subgoal.actions.len()],
                close_attempted: false,
                close_done: false,
                actions_taken: 0,
            })
            .collect();
        Self {
            contract,
            states,
            current: 0,
            scroll_limit,
        }
    }

    pub(crate) fn current_subgoal(&self) -> Option<&Subgoal> {
        self.contract.subgoals.get(self.current)
    }

    fn current_state(&self) -> Option<&SubgoalState> {
        self.states.get(self.current)
    }

    fn current_state_mut(&mut self) -> Option<&mut SubgoalState> {
        self.states.get_mut(self.current)
    }

    pub(crate) fn remaining(&self) -> Vec<usize> {
        let Some(subgoal) = self.current_subgoal() else {
            return Vec::new();
        };
        let Some(state) = self.current_state() else {
            return Vec::new();
        };
        state
            .done
            .iter()
            .enumerate()
            .filter_map(|(index, done)| {
                let action = &subgoal.actions[index];
                let uses = state.uses.get(index).copied().unwrap_or(0);
                (!*done && (!action.is_scroll() || uses < self.scroll_limit)).then_some(index)
            })
            .collect()
    }

    pub(crate) fn is_attempted(&self, choice: Choice) -> bool {
        let Some(state) = self.current_state() else {
            return false;
        };
        match choice {
            Choice::Action(index) => state.attempted.get(index).copied().unwrap_or(false),
            Choice::ClosePopup => state.close_attempted,
            Choice::None => false,
        }
    }

    /// Whether selecting this choice would repeat an execution. Scrolls are
    /// the exception until their per-subgoal use limit is reached.
    pub(crate) fn is_repeat(&self, choice: Choice) -> bool {
        if let Choice::Action(index) = choice
            && let Some(action) = self
                .current_subgoal()
                .and_then(|subgoal| subgoal.actions.get(index))
            && action.is_scroll()
        {
            return self.current_state().is_none_or(|state| {
                state.uses.get(index).copied().unwrap_or(0) >= self.scroll_limit
            });
        }
        self.is_attempted(choice)
    }

    pub(crate) fn mark_attempted(&mut self, choice: Choice) {
        let Some(state) = self.current_state_mut() else {
            return;
        };
        match choice {
            Choice::Action(index) => {
                if let Some(attempted) = state.attempted.get_mut(index) {
                    *attempted = true;
                }
            }
            Choice::ClosePopup => state.close_attempted = true,
            Choice::None => {}
        }
    }

    pub(crate) fn mark_done(&mut self, choice: Choice) {
        let is_scroll = self
            .current_subgoal()
            .and_then(|subgoal| match choice {
                Choice::Action(index) => subgoal.actions.get(index),
                _ => None,
            })
            .is_some_and(|action| action.is_scroll());
        let scroll_limit = self.scroll_limit;
        let Some(state) = self.current_state_mut() else {
            return;
        };
        match choice {
            Choice::Action(index) => {
                if is_scroll {
                    let reached = {
                        let Some(uses) = state.uses.get_mut(index) else {
                            return;
                        };
                        *uses = uses.saturating_add(1);
                        *uses >= scroll_limit
                    };
                    if reached && let Some(done) = state.done.get_mut(index) {
                        *done = true;
                    }
                } else if let Some(done) = state.done.get_mut(index) {
                    *done = true;
                }
            }
            Choice::ClosePopup => state.close_done = true,
            Choice::None => {}
        }
    }

    pub(crate) fn all_options_done(&self) -> bool {
        let Some(subgoal) = self.current_subgoal() else {
            return false;
        };
        let Some(state) = self.current_state() else {
            return false;
        };
        subgoal
            .actions
            .iter()
            .enumerate()
            .all(|(index, _)| state.done.get(index).copied().unwrap_or(false))
    }

    pub(crate) fn actions_taken(&self) -> usize {
        self.current_state().map_or(0, |state| state.actions_taken)
    }

    pub(crate) fn record_action(&mut self) {
        if let Some(state) = self.current_state_mut() {
            state.actions_taken += 1;
        }
    }

    pub(crate) fn advance(&mut self) {
        self.current += 1;
    }

    pub(crate) fn done_descriptions(&self) -> Vec<String> {
        let Some(subgoal) = self.current_subgoal() else {
            return Vec::new();
        };
        let Some(state) = self.current_state() else {
            return Vec::new();
        };
        let mut descriptions = subgoal
            .actions
            .iter()
            .enumerate()
            .filter(|(index, _)| {
                state.done.get(*index).copied().unwrap_or(false)
                    || state.uses.get(*index).copied().unwrap_or(0) > 0
            })
            .map(|(_, action)| action.description())
            .collect::<Vec<_>>();
        if state.close_done {
            descriptions.push("close_popup".into());
        }
        descriptions
    }

    /// Builds an action only after Valen has supplied the required point.
    pub(crate) fn step(
        &self,
        choice: Choice,
        point: Option<NormPoint>,
    ) -> Result<Step, ModelError> {
        let subgoal = self
            .current_subgoal()
            .ok_or_else(|| ModelError::BadResponse("delegation has no current subgoal".into()))?;
        match choice {
            Choice::Action(index) => subgoal
                .actions
                .get(index)
                .ok_or_else(|| ModelError::BadResponse("delegated action index is invalid".into()))?
                .step(point),
            Choice::ClosePopup => {
                let point = point.ok_or_else(|| {
                    ModelError::BadResponse("close_popup needs a located point".into())
                })?;
                Ok(Step::Act {
                    action: Action::Click {
                        at: point,
                        button: MouseButton::Left,
                        count: 1,
                    },
                    target: "popup close control".into(),
                    note: None,
                    risk: false,
                    why_risky: String::new(),
                })
            }
            Choice::None => Err(ModelError::BadResponse(
                "none is a control signal, not an action".into(),
            )),
        }
    }
}
