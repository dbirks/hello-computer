//! A policy that keeps its conversation instead of rebuilding every prompt.
//!
//! The first request is the same prompt as `DirectPolicy`. Later requests
//! retain every earlier message and add only the previous raw answer and the
//! new turn. A fresh `DirectPolicy` request is used whenever the conversation
//! cannot grow safely: the image limit, ledger compaction, or a corrected
//! goal. The senior never reads the conversation: every senior call, and the
//! done check over a senior answer, carries a fresh request with one picture.

use std::{fmt, sync::Arc};

use agent_types::{
    ChatModel, ChatPart, ChatRequest, ChatResponse, ChatRole, ChatTurn, Decider, ModelError,
    Recorder, TraceEvent,
};

use crate::{
    aim, check_done, direct,
    engine::goal_now::{GoalState, user_updates},
    ledger::Ledger,
    policy::{Policy, Step, StepContext},
    recipe_hint,
    replay::Recipe,
    senior,
};

pub struct GrowingPolicy {
    model: Arc<dyn ChatModel>,
    max_images: usize,
    /// All messages through the last successful answer, ready to prefix the
    /// next request. Cloning these turns clones image Arcs, never pixels.
    conversation: Vec<ChatTurn>,
    /// The ledger included in the last successful request. Appends can then
    /// be sent without repeating the goal or old facts.
    ledger_lines: Vec<String>,
    goal_state: GoalState,
    /// Set by a successful ledger summarization or a corrected goal; cleared
    /// only after a fresh request has produced a parsable answer.
    restart: bool,
    /// Whether the type-at-cursor option is on. With it on, a "type" answer
    /// at x 0, y 0 types without a click, and the planner instructions carry
    /// the type-at-cursor paragraph. Off, the parser and the prompt stay
    /// exactly as before.
    type_at_cursor: bool,
    /// Whether the one-step-typing option is on. With it on, the planner
    /// instructions carry the one-step-typing sentence at the end of the
    /// "type" line. Off, the prompt stays exactly as before.
    one_step_typing: bool,
    /// The system prompt the first request of a conversation carries: the
    /// base instructions, or the variant the two options build together.
    /// Later requests keep it by retaining the conversation.
    system_prompt: String,
    /// The recorded recipe the hint paragraph is built from, when the host
    /// found one for this run. Its paragraph rides in the first user
    /// message of every fresh request and in no later message, so the
    /// prompt prefix stays the same from turn to turn.
    recipe_hint: Option<recipe_hint::RecipeHint>,
    /// Whether the first turn already recorded the hint escalation; the
    /// record happens once per run, on the first request that carries the
    /// paragraph.
    hint_traced: bool,
    /// Whether the done check is on. With it on, a done answer on a goal
    /// with several parts asks once more before the run ends; see the
    /// [`check_done`] module.
    check_done: bool,
    /// How many done checks this run has made, so the cap in
    /// [`check_done::MAX_CHECKS`] holds across turns.
    done_checks: usize,
    /// The Valen aim check; off unless `[engine] valen_aim` is on and a
    /// decision model is configured. See the `aim` module.
    aim: aim::Aim,
    /// The senior model that takes the decisive turns, or `None` when the
    /// option is off and the planner drives every turn. The hosts build it
    /// from `[engine] senior_model`; see the `senior` module for the rules.
    senior: Option<Arc<dyn ChatModel>>,
    /// The last steps this policy returned, newest last and at most
    /// [`senior::REPEAT_MEMORY`] of them: the history the repeat rule
    /// looks back over. Only the senior reads it.
    recent_steps: Vec<Step>,
}

impl fmt::Debug for GrowingPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GrowingPolicy")
            .field("model", &self.model.name())
            .field("max_images", &self.max_images)
            .field("conversation_turns", &self.conversation.len())
            .field("recipe_hint", &self.recipe_hint.is_some())
            .field("check_done", &self.check_done)
            .field("done_checks", &self.done_checks)
            .field("senior", &self.senior.as_ref().map(|senior| senior.name()))
            .finish()
    }
}

impl GrowingPolicy {
    /// Build a conversation that retains at most `max_images` screenshots.
    #[must_use]
    pub fn new(model: Arc<dyn ChatModel>, max_images: usize) -> Self {
        Self {
            model,
            // A request must carry the newest screenshot. Treat a zero limit
            // as one rather than creating requests that cannot obey it.
            max_images: max_images.max(1),
            conversation: Vec::new(),
            ledger_lines: Vec::new(),
            goal_state: GoalState::default(),
            restart: false,
            type_at_cursor: false,
            one_step_typing: false,
            system_prompt: direct::SYSTEM_PROMPT.to_owned(),
            recipe_hint: None,
            hint_traced: false,
            check_done: false,
            done_checks: 0,
            aim: aim::Aim::default(),
            senior: None,
            recent_steps: Vec::new(),
        }
    }

    /// Turns the type-at-cursor option on or off. The engine reads `[engine]
    /// type_at_cursor` for this; the hosts wire it where they build the
    /// policy. With it on, the planner instructions gain the type-at-cursor
    /// paragraph and a "type" answer at x 0, y 0 becomes typing without a
    /// click. Off, the parser and the prompt stay byte-for-byte as before.
    #[must_use]
    pub fn with_type_at_cursor(mut self, enabled: bool) -> Self {
        self.type_at_cursor = enabled;
        self.refresh_system_prompt();
        self
    }

    /// Turns the one-step-typing option on or off. The engine reads
    /// `[engine] one_step_typing` for this; the hosts wire it where they
    /// build the policy. With it on, the planner instructions gain the
    /// one-step-typing sentence at the end of the "type" line, next to the
    /// type-at-cursor paragraph when that option is on too. Off, the prompt
    /// stays byte-for-byte as before.
    #[must_use]
    pub fn with_one_step_typing(mut self, enabled: bool) -> Self {
        self.one_step_typing = enabled;
        self.refresh_system_prompt();
        self
    }

    /// Recomputes the system prompt from both options, so the two builders
    /// can run in any order and every request carries the prompt the config
    /// asks for.
    fn refresh_system_prompt(&mut self) {
        self.system_prompt = direct::system_prompt(self.type_at_cursor, self.one_step_typing);
    }

    /// Sets the recorded recipe the hint paragraph is built from, or `None`
    /// for plain growing. The engine reads `[engine] recipe_hint` for this;
    /// the hosts wire it where they build the policy. With a recipe, the
    /// first user message of a conversation carries one paragraph with the
    /// steps an earlier run used; no later message repeats it, so the
    /// prompt prefix stays the same from turn to turn. The planner still
    /// decides every step. Off, every request stays byte-for-byte as
    /// before.
    #[must_use]
    pub fn with_recipe_hint(mut self, recipe: Option<Recipe>) -> Self {
        // A recipe with no step the planner can read has nothing to say.
        self.recipe_hint = recipe
            .map(|recipe| recipe_hint::RecipeHint::new(&recipe))
            .filter(|hint| hint.steps() > 0);
        self
    }

    /// Turns the done check on or off. The engine reads `[engine]
    /// check_done` for this; the hosts wire it where they build the policy.
    /// With it on, a done answer on a goal with several parts asks once more
    /// before the run ends, up to [`check_done::MAX_CHECKS`] times per run;
    /// the second answer counts. Off, every request stays byte-for-byte as
    /// before.
    #[must_use]
    pub fn with_check_done(mut self, enabled: bool) -> Self {
        self.check_done = enabled;
        self
    }

    /// Turns the Valen aim check on or off, the same way
    /// [`DirectPolicy::with_valen_aim`] does: the engine reads
    /// `[engine] valen_aim` for this, and the check needs a decision
    /// model — `decider` is `None` when the config names none, and the
    /// option then stays off, with one warning. The conversation keeps the
    /// planner's own answer unchanged; only the action that is carried out
    /// gets the aimed point.
    #[must_use]
    pub fn with_valen_aim(mut self, decider: Option<Arc<dyn Decider>>, enabled: bool) -> Self {
        self.aim = aim::Aim::new(decider, enabled);
        self
    }

    /// Turns the senior on or off. The engine reads `[engine]
    /// senior_model` for this; the hosts build the second client from the
    /// planner config and wire it here. With a senior, the rules of the
    /// [`senior`] module decide every turn: it takes the turns a new
    /// correction, an unchanged screen, an end, a risky step and a repeat
    /// mark, and the planner drives the rest. Off — `None` — every
    /// request, event and action stays byte-for-byte as before.
    #[must_use]
    pub fn with_senior(mut self, senior: Option<Arc<dyn ChatModel>>) -> Self {
        self.senior = senior;
        self
    }
}

#[async_trait::async_trait]
impl Policy for GrowingPolicy {
    fn name(&self) -> &str {
        "growing"
    }

    fn system_prompt(&self) -> &str {
        &self.system_prompt
    }

    async fn next_step(
        &mut self,
        ctx: StepContext<'_>,
        recorder: &dyn Recorder,
    ) -> Result<Step, ModelError> {
        let correction = self.goal_state.corrected(ctx.ledger);
        let had_goal_now = self.goal_state.goal_now().is_some();
        // The restatement after a correction is asked from the senior too,
        // when a senior is configured; from the planner as before otherwise.
        let restatement: &dyn ChatModel = match &self.senior {
            Some(senior) => &**senior,
            None => &*self.model,
        };
        if correction {
            self.goal_state
                .restatement(restatement, &ctx, recorder)
                .await;
        }
        // A successful restatement needs a fresh goal zone. If an older
        // restatement is cleared by a failed new one, fresh is needed too so
        // the old answer cannot leave contradictory goal text behind.
        let correction_restart =
            correction && (had_goal_now || self.goal_state.goal_now().is_some());
        if correction_restart {
            // Keep the fresh-request decision if this answer fails; otherwise
            // a retry could append to a conversation with a stale restated goal.
            self.restart = true;
        }
        let new_lines = self.new_ledger_lines(ctx.ledger);
        let mut restart = self.restart || correction_restart || new_lines.is_none();
        if self.conversation.is_empty()
            || image_count(&self.conversation).saturating_add(1) > self.max_images
        {
            restart = true;
        }
        // The hint rides in the first message of the conversation and in no
        // later one; the record of it happens once, on the first request
        // that carries the paragraph. The bench keeps this reason out of
        // the escalation score: the planner decides every step anyway.
        if let Some(hint) = &self.recipe_hint
            && !self.hint_traced
        {
            recorder.record(&TraceEvent::Escalation {
                tick: ctx.tick,
                reason: recipe_hint::escalation_reason(hint.steps()),
            });
            self.hint_traced = true;
        }

        let (request, prompt) = if restart {
            self.fresh_request(&ctx)
        } else {
            self.continuation_request(&ctx, new_lines.unwrap_or_default())
        };
        // The senior takes the turn INSTEAD of the planner, before anyone
        // else is asked, when a new user correction arrived with this turn
        // or the last action left the screen unchanged. Without a senior
        // the planner is asked as it is today.
        if self.senior.is_some()
            && let Some(reason) = senior::before_planner(correction, ctx.last)
        {
            return self
                .senior_instead(&ctx, recorder, request, senior::escalation_reason(reason))
                .await;
        }
        recorder.record(&TraceEvent::PlannerRequest {
            tick: ctx.tick,
            effort: direct::effort_name(ctx.effort).into(),
            prompt,
        });

        let response = self.model.complete(request.clone()).await?;
        // Match DirectPolicy's correction bookkeeping for a received answer;
        // the conversation itself is committed only after parsing succeeds.
        self.goal_state.decided(ctx.ledger);
        recorder.record(&TraceEvent::PlannerResponse {
            tick: ctx.tick,
            text: response.text.clone(),
            latency_ms: direct::duration_millis(response.latency),
            usage: response.usage,
            action_ready_ms: None,
            waited_ms: None,
        });
        let mut step = direct::parse_step_with(&response, self.type_at_cursor)?;
        // The answer the conversation and the run keep. The senior's answer
        // replaces the planner's when the senior takes a thrown-away answer;
        // the planner's stands while the senior fails.
        let mut used = response;
        let mut from_planner = true;
        // The turns of the fresh request the senior was asked with, when
        // the senior took the turn: the done check asks the senior on the
        // fresh request too, never on the growing conversation.
        let mut senior_ask: Option<Vec<ChatTurn>> = None;
        if let Some(senior_model) = self.senior.as_deref()
            && let Some(reason) = senior::after_planner(&step, &self.recent_steps)
        {
            recorder.record(&TraceEvent::Escalation {
                tick: ctx.tick,
                reason: senior::escalation_reason(reason),
            });
            // The senior gets a fresh request with one picture, never the
            // growing conversation: it has none of it in its cache, and a
            // request without it is the fast call it was built for.
            let senior_request = self.fresh_request(&ctx);
            match ask_senior(
                senior_model,
                &senior_request.0,
                &ctx,
                recorder,
                self.type_at_cursor,
            )
            .await
            {
                Ok((senior_response, senior_step)) => {
                    // The senior's answer is final, also when it says the
                    // same; the planner's answer is thrown away.
                    used = senior_response;
                    step = senior_step;
                    from_planner = false;
                    senior_ask = Some(senior_request.0.turns);
                }
                Err(error) => {
                    // The senior failed: the planner's answer stands when
                    // there is one, and the run goes on with it.
                    tracing::warn!("the senior failed: {error}");
                    recorder.record(&TraceEvent::Escalation {
                        tick: ctx.tick,
                        reason: senior::error_reason(),
                    });
                }
            }
        }
        let conversation = if self.check_done
            && matches!(step, Step::Done { .. })
            && self.done_checks < check_done::MAX_CHECKS
            && check_done::has_parts(ctx.goal, !user_updates(ctx.ledger).is_empty())
        {
            self.done_checks += 1;
            // The check asks the model whose answer stands: the senior when
            // its answer is the one kept, the planner otherwise.
            let checker: &dyn ChatModel = match &self.senior {
                Some(senior) if !from_planner => &**senior,
                _ => &*self.model,
            };
            // The commit grows from the planner's own conversation; the
            // question is asked on the fresh request when the senior's
            // answer stands, and on the conversation itself otherwise.
            let ask_base = senior_ask.unwrap_or_else(|| request.turns.clone());
            let (checked_step, kept) = check_done::confirm(
                checker,
                &ctx,
                request.turns,
                ask_base,
                self.aim.enabled(),
                &used,
                step,
                self.type_at_cursor,
                recorder,
            )
            .await;
            step = checked_step;
            kept
        } else {
            // used.text is the server's answer that was kept, not a
            // re-serialized JSON value.
            conversation_with(request.turns, &used)
        };

        // The planner decided; the decision model aims the point of a
        // click, fill or hover when it can, and keeps the planner's point
        // for every other answer. Only steps that come from the planner are
        // aimed, never the senior's: the senior chose the point itself. This
        // runs after the final step of the turn is known, and the
        // conversation above keeps the answer word for word: only the
        // action that is carried out gets the aimed point.
        let step = if from_planner {
            self.aim.refine(step, &ctx, recorder).await
        } else {
            step
        };

        self.finish_turn(&ctx, conversation, &step);
        Ok(step)
    }

    async fn summarize(&mut self, lines: &[String]) -> Result<String, ModelError> {
        let summary = direct::summarize_with_model(&*self.model, lines).await?;
        // The engine compacts after this call returns. The next request must
        // not try to append a delta to a ledger whose old lines disappeared.
        self.restart = true;
        Ok(summary)
    }
}

impl GrowingPolicy {
    /// The request the policy sends when it starts its conversation again:
    /// the fresh request with the system prompt, the goal zone, the recipe
    /// hint of the run and one picture of this turn, built from the one
    /// [`direct::planner_request_with_hint`]. Both the restart branch of
    /// `next_step` and every senior call build from it, so the senior
    /// always sees exactly what a fresh conversation would see, and the
    /// planner's own requests keep their shape.
    fn fresh_request(&self, ctx: &StepContext<'_>) -> (ChatRequest, String) {
        direct::planner_request_with_hint(
            ctx,
            self.goal_state.goal_now(),
            self.recipe_hint
                .as_ref()
                .map(recipe_hint::RecipeHint::paragraph),
            &self.system_prompt,
            self.aim.enabled(),
        )
    }

    /// The senior takes the turn INSTEAD of the planner: it is asked with a
    /// fresh request — the one the policy sends when it starts its
    /// conversation again — and its answer is the turn's decision, word for
    /// word. It never sees the growing conversation: the senior has none of
    /// it in its cache, and a request without it is the fast call it was
    /// built for. The planner's conversation keeps growing as before: the
    /// request the planner would have got, with the senior's answer word
    /// for word appended to it. When the senior fails, there is no planner
    /// answer to fall back to, so the planner is asked with its normal
    /// request; the run fails only when both fail.
    async fn senior_instead(
        &mut self,
        ctx: &StepContext<'_>,
        recorder: &dyn Recorder,
        request: ChatRequest,
        reason: String,
    ) -> Result<Step, ModelError> {
        recorder.record(&TraceEvent::Escalation {
            tick: ctx.tick,
            reason,
        });
        let senior_request = self.fresh_request(ctx);
        match self.ask_the_senior(&senior_request.0, ctx, recorder).await {
            Ok((response, step)) => {
                // The decision is made: these corrections will not trigger
                // another restatement until a new correction arrives.
                self.goal_state.decided(ctx.ledger);
                let conversation = conversation_with(request.turns, &response);
                self.finish_turn(ctx, conversation, &step);
                Ok(step)
            }
            Err(error) => {
                tracing::warn!("the senior failed: {error}");
                recorder.record(&TraceEvent::Escalation {
                    tick: ctx.tick,
                    reason: senior::error_reason(),
                });
                // The planner is asked with its normal request, the one
                // this turn built for it.
                self.planner_fallback(ctx, recorder, request).await
            }
        }
    }

    /// The senior call of an instead-of turn: the fresh request, traced
    /// like any other call. The `Err` is the failed call or the unreadable
    /// answer; the caller decides what stands.
    async fn ask_the_senior(
        &self,
        request: &ChatRequest,
        ctx: &StepContext<'_>,
        recorder: &dyn Recorder,
    ) -> Result<(ChatResponse, Step), ModelError> {
        let Some(senior) = self.senior.as_deref() else {
            // The caller filters on a senior being set; this cannot happen.
            return Err(ModelError::BadResponse("no senior configured".into()));
        };
        ask_senior(senior, request, ctx, recorder, self.type_at_cursor).await
    }

    /// The planner call of the turn the senior failed to take: the request
    /// is asked of the planner, traced like any other, and its answer is
    /// the turn's decision. The run fails when this call fails, as it does
    /// without the senior.
    async fn planner_fallback(
        &mut self,
        ctx: &StepContext<'_>,
        recorder: &dyn Recorder,
        request: ChatRequest,
    ) -> Result<Step, ModelError> {
        recorder.record(&TraceEvent::PlannerRequest {
            tick: ctx.tick,
            effort: direct::effort_name(ctx.effort).into(),
            prompt: prompt_from_turns(&request.turns),
        });
        let response = self.model.complete(request.clone()).await?;
        self.goal_state.decided(ctx.ledger);
        recorder.record(&TraceEvent::PlannerResponse {
            tick: ctx.tick,
            text: response.text.clone(),
            latency_ms: direct::duration_millis(response.latency),
            usage: response.usage,
            action_ready_ms: None,
            waited_ms: None,
        });
        let step = direct::parse_step_with(&response, self.type_at_cursor)?;
        // The step comes from the planner; the aim check refines it.
        let step = self.aim.refine(step, ctx, recorder).await;
        let conversation = conversation_with(request.turns, &response);
        self.finish_turn(ctx, conversation, &step);
        Ok(step)
    }

    /// Commit one finished turn: the conversation, the ledger lines and the
    /// restart flag, plus the step in the repeat history the senior's rules
    /// look back over. The history only fills with a senior configured; the
    /// option-off policy keeps no state the option-on policy reads.
    fn finish_turn(&mut self, ctx: &StepContext<'_>, conversation: Vec<ChatTurn>, step: &Step) {
        self.conversation = conversation;
        self.ledger_lines = ctx.ledger.lines().to_vec();
        self.restart = false;
        if self.senior.is_some() {
            self.recent_steps.push(step.clone());
            if self.recent_steps.len() > senior::REPEAT_MEMORY {
                self.recent_steps.remove(0);
            }
        }
    }
}

impl GrowingPolicy {
    /// Return only lines appended since the last successful request. `None`
    /// means the ledger was compacted or otherwise changed in place.
    fn new_ledger_lines(&self, ledger: &Ledger) -> Option<Vec<String>> {
        let current = ledger.lines();
        let previous = self.ledger_lines.as_slice();
        if !current.starts_with(previous) {
            return None;
        }
        Some(current[previous.len()..].to_vec())
    }

    /// Extend the saved conversation with one new user message. The old
    /// messages are cloned unchanged; only the delta and volatile tail are new.
    fn continuation_request(
        &self,
        ctx: &StepContext<'_>,
        new_lines: Vec<String>,
    ) -> (ChatRequest, String) {
        let mut parts = Vec::with_capacity(3);
        // An empty text part is not valid for every model server.
        if !new_lines.is_empty() {
            parts.push(ChatPart::Text(format!(
                "New since last turn:\n{}",
                new_lines.join("\n")
            )));
        }
        let tail = direct::volatile_tail(ctx.window, ctx.last, ctx.tick, ctx.turn_limit);
        parts.push(ChatPart::Text(tail));
        parts.push(ChatPart::Image(Arc::clone(&ctx.frame.image)));
        let mut turns = self.conversation.clone();
        turns.push(ChatTurn {
            role: ChatRole::User,
            parts,
        });
        let request = direct::planner_request_from_turns(turns, ctx.effort, self.aim.enabled());
        let prompt = prompt_from_turns(&request.turns);
        (request, prompt)
    }
}

/// The conversation with one answer appended word for word: the server's
/// answer text, not a re-serialized JSON value.
fn conversation_with(request_turns: Vec<ChatTurn>, answer: &ChatResponse) -> Vec<ChatTurn> {
    let mut turns = request_turns;
    turns.push(ChatTurn::text(ChatRole::Assistant, answer.text.clone()));
    turns
}

/// Ask the senior with the request the caller gives it — a fresh request in
/// every call, never the growing conversation — traced like any other call:
/// one `PlannerRequest` before the call and one `PlannerResponse` after it.
/// The `Err` is the failed call or the unreadable answer; the caller decides
/// which answer stands.
async fn ask_senior(
    senior: &dyn ChatModel,
    request: &ChatRequest,
    ctx: &StepContext<'_>,
    recorder: &dyn Recorder,
    type_at_cursor: bool,
) -> Result<(ChatResponse, Step), ModelError> {
    recorder.record(&TraceEvent::PlannerRequest {
        tick: ctx.tick,
        effort: direct::effort_name(ctx.effort).into(),
        prompt: prompt_from_turns(&request.turns),
    });
    let response = senior.complete(request.clone()).await?;
    recorder.record(&TraceEvent::PlannerResponse {
        tick: ctx.tick,
        text: response.text.clone(),
        latency_ms: direct::duration_millis(response.latency),
        usage: response.usage,
        action_ready_ms: None,
        waited_ms: None,
    });
    let step = direct::parse_step_with(&response, type_at_cursor)?;
    Ok((response, step))
}

/// Trace prompts contain every text part, including earlier answers, but no
/// image payloads. This is the same flattening DirectPolicy uses for its two
/// user text zones.
pub(crate) fn prompt_from_turns(turns: &[ChatTurn]) -> String {
    turns
        .iter()
        .flat_map(|turn| turn.parts.iter())
        .filter_map(|part| match part {
            ChatPart::Text(text) => Some(text.as_str()),
            ChatPart::Image(_) => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn image_count(turns: &[ChatTurn]) -> usize {
    turns
        .iter()
        .map(|turn| {
            turn.parts
                .iter()
                .filter(|part| matches!(part, ChatPart::Image(_)))
                .count()
        })
        .sum()
}
