//! A policy that keeps its conversation instead of rebuilding every prompt.
//!
//! The first request is the same prompt as `DirectPolicy`. Later requests
//! retain every earlier message and add only the previous raw answer and the
//! new turn. A fresh `DirectPolicy` request is used whenever the conversation
//! cannot grow safely: the image limit, ledger compaction, or a corrected
//! goal. The senior never reads the conversation: every senior call carries
//! a fresh request with one picture.

use std::{fmt, sync::Arc};

use agent_types::{
    ChatModel, ChatPart, ChatRequest, ChatResponse, ChatRole, ChatTurn, Decider, ModelError,
    Recorder, TraceEvent,
};
use image::RgbImage;

use crate::{
    aim, direct,
    engine::goal_now::GoalState,
    ledger::Ledger,
    policy::{Handover, Policy, Step, StepContext},
    senior,
};

/// The text that stands in place of a picture the growing conversation
/// dropped. The conversation keeps every answer and the order of every text
/// part; only the picture payload is gone.
const REMOVED_IMAGE_TEXT: &str = "(screenshot removed)";

/// A growing conversation that keeps dropping pictures instead of starting
/// afresh can grow without bound. Once it holds more assistant answers than
/// this, it starts afresh as before, so a very long run stays bounded.
const MAX_RETAINED_TURNS: usize = 60;

/// Every reason the picture dropping records starts with this prefix; the
/// bench reads it through [`is_pictures_removed_reason`] to keep the records
/// out of the escalation score.
const PICTURES_REMOVED_PREFIX: &str = "pictures_removed";

/// The two sentences a request with a recipe handover carries around the
/// extra picture: what the handover is, and what the model must do about
/// the step — check the two pictures and repeat the step only when it did
/// not take effect. Exact wording, tested.
const HANDOVER_BEFORE_TEXT: &str = "The last steps came from a saved recipe of a run that finished such a task. Nobody has checked yet whether the last one took effect. The screen just before it:";
const HANDOVER_AFTER_TEXT: &str = "The screen now, after that step, follows below. Compare the two, also small things such as a count. If the step took effect, do not do it again. If it did not, do it again.";

pub struct GrowingPolicy {
    model: Arc<dyn ChatModel>,
    max_images: usize,
    /// How many screenshots the conversation keeps when the picture limit
    /// would otherwise start it afresh: 0 turns the dropping off and every
    /// request stays byte for byte as before. With 1 or more, the newest
    /// `keep_images - 1` pictures of the retained conversation stay and
    /// every older picture is replaced by [`REMOVED_IMAGE_TEXT`], so with
    /// the picture of the new turn exactly `keep_images` are left and the
    /// earlier answers are kept. Clamped below `max_images` when it is set;
    /// see [`GrowingPolicy::with_keep_images`].
    keep_images: usize,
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
    /// Whether the retry-once option is on. With it on, the planner
    /// instructions replace the "did not work, try a different way" line
    /// with the retry-once line. Off, the prompt stays exactly as before.
    retry_once: bool,
    /// The system prompt the first request of a conversation carries: the
    /// base instructions, or the variant the three options build together.
    /// Later requests keep it by retaining the conversation.
    system_prompt: String,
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
    /// The screen the recipe's last step was decided on, handed over by the
    /// replay policy through [`Policy::handover`]. It stays for exactly one
    /// request, the next one, fresh or continued; the senior never sees it.
    pending_handover: Option<Arc<RgbImage>>,
}

impl fmt::Debug for GrowingPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GrowingPolicy")
            .field("model", &self.model.name())
            .field("max_images", &self.max_images)
            .field("keep_images", &self.keep_images)
            .field("conversation_turns", &self.conversation.len())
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
            keep_images: 0,
            conversation: Vec::new(),
            ledger_lines: Vec::new(),
            goal_state: GoalState::default(),
            restart: false,
            type_at_cursor: false,
            one_step_typing: false,
            retry_once: false,
            system_prompt: direct::SYSTEM_PROMPT.to_owned(),
            aim: aim::Aim::default(),
            senior: None,
            recent_steps: Vec::new(),
            pending_handover: None,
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

    /// Turns the retry-once option on or off. The engine reads `[engine]
    /// retry_once` for this; the hosts wire it where they build the policy.
    /// With it on, the planner instructions replace the "did not work, try
    /// a different way" line with the retry-once line: one repeat when an
    /// action had no effect, then a different way, and a check first before
    /// anything that sends, orders or pays. Off, the prompt stays
    /// byte-for-byte as before.
    #[must_use]
    pub fn with_retry_once(mut self, enabled: bool) -> Self {
        self.retry_once = enabled;
        self.refresh_system_prompt();
        self
    }

    /// Recomputes the system prompt from all three options, so the three
    /// builders can run in any order and every request carries the prompt
    /// the config asks for.
    fn refresh_system_prompt(&mut self) {
        self.system_prompt =
            direct::system_prompt(self.type_at_cursor, self.one_step_typing, self.retry_once);
    }

    /// Turns the picture dropping on or off. The engine reads `[engine]
    /// keep_images` for this; the hosts wire it where they build the
    /// policy. With `keep_images` 0 (the default) the conversation starts
    /// afresh at the picture limit, byte for byte as before. With 1 or more,
    /// the newest `keep_images - 1` pictures are kept and every older one is
    /// replaced by the text `(screenshot removed)`, so the conversation
    /// keeps its answers and only loses picture payloads. `keep_images` must
    /// be below `max_images`; at or above it the value is clamped to
    /// `max_images - 1` (at least 1) with one warning.
    #[must_use]
    pub fn with_keep_images(mut self, keep_images: usize) -> Self {
        self.keep_images = keep_images;
        if self.keep_images > 0 && self.keep_images >= self.max_images {
            // The value cannot stand at or above the limit it is meant to
            // protect; fall back to one below it, never to zero pictures.
            let clamped = self.max_images.saturating_sub(1).max(1);
            tracing::warn!(
                "keep_images {keep_images} is not below max_images {}; using {clamped}",
                self.max_images
            );
            self.keep_images = clamped;
        }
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
        // The handover stays for exactly one request: this one. Taking it
        // here means a failed call loses it, which the option allows.
        let handover = self.pending_handover.take();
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
        if self.conversation.is_empty() {
            restart = true;
        }
        // With the picture dropping on the conversation stays alive past the
        // picture limit and can grow long; bound it by the number of
        // assistant answers it holds. Off, the picture limit still starts the
        // conversation afresh, so it stays short and every request is byte
        // for byte as before.
        if self.keep_images > 0 && assistant_turn_count(&self.conversation) > MAX_RETAINED_TURNS {
            restart = true;
        }
        // The senior takes the turn INSTEAD of the planner, before anyone
        // else is asked, when a new user correction arrived with this turn
        // or the last action left the screen unchanged. Without a senior
        // the planner is asked as it is today. The senior never sees the
        // handover, so when it takes the turn the handover is lost.
        let senior_reason =
            senior::before_planner(correction, ctx.last).filter(|_| self.senior.is_some());
        // The handover needs room for two pictures: the extra one and the
        // one of this turn. With max_images 1 the sentences and the extra
        // picture stay out.
        let handover = handover.filter(|_| self.max_images >= 2 && senior_reason.is_none());
        // The next picture would exceed the limit. Off, the conversation
        // starts afresh, exactly as before. On, the older pictures are
        // dropped instead, so the answers and the order of the texts stay and
        // only the picture payloads go. The extra handover picture counts
        // like any other picture.
        let handover_pictures = usize::from(handover.is_some());
        let images_full =
            image_count(&self.conversation).saturating_add(1 + handover_pictures) > self.max_images;
        if images_full && !restart {
            if self.keep_images == 0 {
                restart = true;
            } else {
                // Keep the newest keep_images - 1 pictures, so with the
                // picture of the new turn exactly keep_images are left.
                let keep = self.keep_images.saturating_sub(1);
                let (conversation, removed) = drop_older_images(&self.conversation, keep);
                self.conversation = conversation;
                recorder.record(&TraceEvent::Escalation {
                    tick: ctx.tick,
                    reason: format!("{PICTURES_REMOVED_PREFIX} ({removed})"),
                });
            }
        }
        let (request, prompt) = if restart {
            self.fresh_request(&ctx, handover.as_ref())
        } else {
            self.continuation_request(&ctx, new_lines.unwrap_or_default(), handover.as_ref())
        };
        if let Some(reason) = senior_reason {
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
        if let Some(senior_model) = self.senior.as_deref()
            && let Some(reason) = senior::after_planner(&step, &self.recent_steps)
        {
            recorder.record(&TraceEvent::Escalation {
                tick: ctx.tick,
                reason: senior::escalation_reason(reason),
            });
            // The senior gets a fresh request with one picture, never the
            // growing conversation: it has none of it in its cache, and a
            // request without it is the fast call it was built for. The
            // senior never sees the handover either.
            let senior_request = self.fresh_request(&ctx, None);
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
        // used.text is the server's answer that was kept, not a
        // re-serialized JSON value.
        let conversation = conversation_with(request.turns, &used);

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

    /// Stores the handover screen for exactly one request: the next one,
    /// fresh or continued. A failed call loses it, which is fine.
    fn handover(&mut self, handover: Handover) {
        self.pending_handover = Some(handover.before);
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
    /// the fresh request with the system prompt, the goal zone and one
    /// picture of this turn, built from the one [`direct::planner_request`].
    /// Both the restart branch of `next_step` and every senior call build
    /// from it, so the senior always sees exactly what a fresh conversation
    /// would see, and the planner's own requests keep their shape. With a
    /// handover the two sentences and the extra picture sit directly before
    /// the volatile tail; the senior always passes `None`.
    fn fresh_request(
        &self,
        ctx: &StepContext<'_>,
        handover: Option<&Arc<RgbImage>>,
    ) -> (ChatRequest, String) {
        let Some(before) = handover else {
            return direct::planner_request(
                ctx,
                self.goal_state.goal_now(),
                &self.system_prompt,
                self.aim.enabled(),
            );
        };
        // The same zones as [`direct::planner_request`], built here because
        // the handover parts sit between the goal zone and the tail.
        let text_a = direct::goal_and_ledger(ctx.goal, ctx.ledger, self.goal_state.goal_now());
        let text_b = direct::volatile_tail(ctx.window, ctx.last, ctx.tick, ctx.turn_limit);
        let parts = vec![
            ChatPart::Text(text_a),
            ChatPart::Text(HANDOVER_BEFORE_TEXT.to_owned()),
            ChatPart::Image(Arc::clone(before)),
            ChatPart::Text(HANDOVER_AFTER_TEXT.to_owned()),
            ChatPart::Text(text_b),
            ChatPart::Image(Arc::clone(&ctx.frame.image)),
        ];
        let turns = vec![
            ChatTurn::text(ChatRole::System, &self.system_prompt),
            ChatTurn {
                role: ChatRole::User,
                parts,
            },
        ];
        let request = direct::planner_request_from_turns(turns, ctx.effort, self.aim.enabled());
        let prompt = prompt_from_turns(&request.turns);
        (request, prompt)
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
        let senior_request = self.fresh_request(ctx, None);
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
    /// messages are cloned unchanged; only the delta and volatile tail are
    /// new. With a handover the two sentences and the extra picture sit
    /// directly before the volatile tail.
    fn continuation_request(
        &self,
        ctx: &StepContext<'_>,
        new_lines: Vec<String>,
        handover: Option<&Arc<RgbImage>>,
    ) -> (ChatRequest, String) {
        let mut parts = Vec::with_capacity(3 + usize::from(handover.is_some()) * 3);
        // An empty text part is not valid for every model server.
        if !new_lines.is_empty() {
            parts.push(ChatPart::Text(format!(
                "New since last turn:\n{}",
                new_lines.join("\n")
            )));
        }
        if let Some(before) = handover {
            parts.push(ChatPart::Text(HANDOVER_BEFORE_TEXT.to_owned()));
            parts.push(ChatPart::Image(Arc::clone(before)));
            parts.push(ChatPart::Text(HANDOVER_AFTER_TEXT.to_owned()));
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

/// True for the reasons the picture dropping records. They say that old
/// pictures were replaced by text; they are not an escalation to the
/// planner, so the bench keeps them out of the escalation score with this.
#[must_use]
pub fn is_pictures_removed_reason(reason: &str) -> bool {
    reason.starts_with(PICTURES_REMOVED_PREFIX)
}

/// The number of assistant answers a conversation holds: the policy's own
/// count of the turns it has answered, used to bound a long conversation.
fn assistant_turn_count(turns: &[ChatTurn]) -> usize {
    turns
        .iter()
        .filter(|turn| turn.role == ChatRole::Assistant)
        .count()
}

/// Take every picture out of `conversation` except the newest `keep` of
/// them, replacing each removed picture with [`REMOVED_IMAGE_TEXT`]. The
/// returned count is how many pictures were removed. The turns, their order,
/// their roles and every text part stay exactly as they are; the
/// conversation only changes where a picture used to be. A removed picture
/// stays removed, so between two removals the conversation only grows at
/// its end and the server's prefix cache keeps working.
fn drop_older_images(conversation: &[ChatTurn], keep: usize) -> (Vec<ChatTurn>, usize) {
    let to_remove = image_count(conversation).saturating_sub(keep);
    let mut removed = 0;
    let turns = conversation
        .iter()
        .map(|turn| {
            let parts = turn
                .parts
                .iter()
                .map(|part| match part {
                    ChatPart::Image(_) if removed < to_remove => {
                        removed += 1;
                        ChatPart::Text(REMOVED_IMAGE_TEXT.to_owned())
                    }
                    other => other.clone(),
                })
                .collect();
            ChatTurn {
                role: turn.role,
                parts,
            }
        })
        .collect();
    (turns, removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbImage;

    /// One user turn: a text part followed by `images` picture parts.
    fn image_turn(text: &str, images: usize) -> ChatTurn {
        let mut parts = vec![ChatPart::Text(text.to_owned())];
        for _ in 0..images {
            parts.push(ChatPart::Image(Arc::new(RgbImage::new(1, 1))));
        }
        ChatTurn {
            role: ChatRole::User,
            parts,
        }
    }

    fn assistant_turn(text: &str) -> ChatTurn {
        ChatTurn::text(ChatRole::Assistant, text)
    }

    fn text_parts(turn: &ChatTurn) -> Vec<&str> {
        turn.parts
            .iter()
            .filter_map(|part| match part {
                ChatPart::Text(text) => Some(text.as_str()),
                ChatPart::Image(_) => None,
            })
            .collect()
    }

    fn turn_image_count(turn: &ChatTurn) -> usize {
        turn.parts
            .iter()
            .filter(|part| matches!(part, ChatPart::Image(_)))
            .count()
    }

    #[test]
    fn dropping_keeps_the_newest_pictures_and_marks_the_older() {
        // Three pictures, keep the newest one: the two older become text.
        let conversation = vec![
            image_turn("first", 2),
            assistant_turn("answer one"),
            image_turn("second", 1),
        ];
        let (dropped, removed) = drop_older_images(&conversation, 1);
        assert_eq!(removed, 2);
        assert_eq!(image_count(&dropped), 1);
        // The first turn lost both pictures and gained two markers, in place.
        assert_eq!(
            text_parts(&dropped[0]),
            vec!["first", "(screenshot removed)", "(screenshot removed)"]
        );
        // The assistant answer and the newest picture turn are untouched.
        assert_eq!(text_parts(&dropped[1]), vec!["answer one"]);
        assert_eq!(dropped[1].role, ChatRole::Assistant);
        assert_eq!(turn_image_count(&dropped[2]), 1);
        assert_eq!(text_parts(&dropped[2]), vec!["second"]);
        assert_eq!(dropped.len(), conversation.len());
    }

    #[test]
    fn keeping_zero_removes_every_picture() {
        let conversation = vec![image_turn("a", 1), assistant_turn("x"), image_turn("b", 2)];
        let (dropped, removed) = drop_older_images(&conversation, 0);
        assert_eq!(removed, 3);
        assert_eq!(image_count(&dropped), 0);
        assert_eq!(text_parts(&dropped[0]), vec!["a", "(screenshot removed)"]);
        assert_eq!(text_parts(&dropped[1]), vec!["x"]);
        assert_eq!(
            text_parts(&dropped[2]),
            vec!["b", "(screenshot removed)", "(screenshot removed)"]
        );
    }

    #[test]
    fn dropping_never_touches_a_conversation_that_already_fits() {
        let conversation = vec![image_turn("a", 1), assistant_turn("x")];
        let (dropped, removed) = drop_older_images(&conversation, 5);
        assert_eq!(removed, 0);
        assert_eq!(image_count(&dropped), 1);
        // No marker was added: the text parts are exactly the originals.
        assert_eq!(text_parts(&dropped[0]), vec!["a"]);
        assert_eq!(text_parts(&dropped[1]), vec!["x"]);
        assert_eq!(dropped.len(), conversation.len());
    }

    #[test]
    fn the_assistant_count_counts_answers_only() {
        let conversation = vec![
            ChatTurn::text(ChatRole::System, "sys"),
            image_turn("a", 1),
            assistant_turn("one"),
            image_turn("b", 1),
            assistant_turn("two"),
        ];
        assert_eq!(assistant_turn_count(&conversation), 2);
        assert_eq!(assistant_turn_count(&[]), 0);
    }

    #[test]
    fn the_pictures_removed_reason_is_recognised() {
        assert!(is_pictures_removed_reason("pictures_removed (3)"));
        assert!(is_pictures_removed_reason("pictures_removed (1)"));
        assert!(!is_pictures_removed_reason("aim_moved (2)"));
        assert!(!is_pictures_removed_reason("bare_recipient"));
    }
}
