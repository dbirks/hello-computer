//! 9-Frame History Ring Buffer & Client-Side `RoutingState` Stall Detector.
//!
//! Invariant: Only call `record_executed_turn` AFTER an action has actually been
//! executed on the OS so aborted, safety-denied, or `watch_only` turns never
//! pollute SkyCUA's history.

use std::collections::VecDeque;

use super::skycua::{
    ActionPlan, AtomicAction, HistoryItem, ObservationMeta, RouteName, RoutingState, SkyCuaMode,
};

pub const MAX_HISTORY_FRAMES: usize = 9;
pub const DEFAULT_FRAME_DIFF_THRESHOLD: f32 = 0.002;
pub const DEFAULT_REPEAT_COORD_EPSILON: f32 = 0.025;
pub const DEFAULT_MAX_ESCALATIONS: u32 = 12;

#[derive(Debug, Clone)]
pub struct HistoryEntry {
    pub step: u32,
    pub width: u32,
    pub height: u32,
    pub png_bytes: Vec<u8>,
    pub luma_thumb: Vec<u8>,
    pub accepted_route: RouteName,
    pub plan: ActionPlan,
    pub feedback: String,
    pub native_response: Option<String>,
}

pub struct RoutingTracker {
    history: VecDeque<HistoryEntry>,
    same_frame_count: u32,
    repeat_action_count: u32,
    stall_count: u32,
    escalations_used: u32,
    sticky_remaining: u32,
    verify_before_finish: bool,
    max_slow_steps_per_ep: u32,
    diff_threshold: f32,
    coord_epsilon: f32,
}

impl RoutingTracker {
    pub fn new(verify_before_finish: bool) -> Self {
        Self {
            history: VecDeque::with_capacity(MAX_HISTORY_FRAMES),
            same_frame_count: 0,
            repeat_action_count: 0,
            stall_count: 0,
            escalations_used: 0,
            sticky_remaining: 0,
            verify_before_finish,
            max_slow_steps_per_ep: DEFAULT_MAX_ESCALATIONS,
            diff_threshold: DEFAULT_FRAME_DIFF_THRESHOLD,
            coord_epsilon: DEFAULT_REPEAT_COORD_EPSILON,
        }
    }

    pub fn with_thresholds(
        mut self,
        diff_threshold: f32,
        coord_epsilon: f32,
        max_slow_steps_per_ep: u32,
    ) -> Self {
        self.diff_threshold = diff_threshold;
        self.coord_epsilon = coord_epsilon;
        self.max_slow_steps_per_ep = max_slow_steps_per_ep;
        self
    }

    pub fn reset(&mut self) {
        self.history.clear();
        self.same_frame_count = 0;
        self.repeat_action_count = 0;
        self.stall_count = 0;
        self.escalations_used = 0;
        self.sticky_remaining = 0;
    }

    /// Normalized fraction of changed pixels between two equal-size downsampled
    /// luma buffers (channel delta > 6 counts as changed).
    pub fn frame_diff_ratio(a: &[u8], b: &[u8]) -> f32 {
        if a.is_empty() || a.len() != b.len() {
            return 1.0;
        }
        let changed = a
            .iter()
            .zip(b.iter())
            .filter(|(&pa, &pb)| pa.abs_diff(pb) > 6)
            .count();
        changed as f32 / a.len() as f32
    }

    /// Evaluates screen diff against the last executed frame and builds the
    /// upstream `RoutingState` for the next `/v1/cua/act` call.
    pub fn evaluate_before_request(
        &mut self,
        current_luma: &[u8],
        mode: SkyCuaMode,
    ) -> (RoutingState, f32) {
        let diff_ratio = match self.history.back() {
            Some(prev) => Self::frame_diff_ratio(&prev.luma_thumb, current_luma),
            None => 1.0,
        };

        if self.history.back().is_some() && diff_ratio < self.diff_threshold {
            self.same_frame_count += 1;
        } else {
            self.same_frame_count = 0;
        }

        let stall_detected = self.same_frame_count > 0 || self.repeat_action_count > 0;
        if stall_detected {
            self.stall_count += 1;
        }

        // Upstream `wire.py` rejects non-zero `max_slow_steps_per_ep` on native-only modes.
        let max_slow = if mode.is_native_only() {
            0
        } else {
            self.max_slow_steps_per_ep
        };

        let state = RoutingState {
            escalations_used: self.escalations_used,
            sticky_remaining: self.sticky_remaining,
            stall_detected,
            stall_count: self.stall_count,
            repeat_action_count: self.repeat_action_count,
            same_frame_count: self.same_frame_count,
            verify_before_finish: self.verify_before_finish && !mode.is_native_only(),
            max_slow_steps_per_ep: max_slow,
        };
        (state, diff_ratio)
    }

    /// Call ONLY after the action plan actually executed on the OS.
    #[allow(clippy::too_many_arguments)]
    pub fn record_executed_turn(
        &mut self,
        step: u32,
        width: u32,
        height: u32,
        png_bytes: Vec<u8>,
        luma_thumb: Vec<u8>,
        plan: ActionPlan,
        accepted_route: RouteName,
        feedback: String,
    ) {
        if accepted_route.is_slow() {
            self.escalations_used += 1;
        }

        let is_repeat = self
            .history
            .back()
            .and_then(|prev| prev.plan.actions.first())
            .zip(plan.actions.first())
            .map(|(prev_act, next_act)| self.actions_equivalent(prev_act, next_act))
            .unwrap_or(false);

        if is_repeat {
            self.repeat_action_count += 1;
        } else {
            self.repeat_action_count = 0;
        }

        if self.history.len() == MAX_HISTORY_FRAMES {
            self.history.pop_front();
        }

        let native_response = if accepted_route.is_slow() {
            plan.raw_text.clone()
        } else {
            None
        };

        self.history.push_back(HistoryEntry {
            step,
            width,
            height,
            png_bytes,
            luma_thumb,
            accepted_route,
            plan,
            feedback,
            native_response,
        });
    }

    /// Produces aligned `(history_items, history_frames_meta, history_png_bytes)`
    /// strictly satisfying upstream `len(history_frames) <= 9 && len(history_frames) <= len(history)`.
    pub fn build_wire_history(&self) -> (Vec<HistoryItem>, Vec<ObservationMeta>, Vec<Vec<u8>>) {
        let mut items = Vec::with_capacity(self.history.len());
        let mut metas = Vec::with_capacity(self.history.len());
        let mut pngs = Vec::with_capacity(self.history.len());

        for (idx, entry) in self.history.iter().enumerate() {
            let part_name = format!("history_{idx}");
            items.push(HistoryItem {
                step: entry.step,
                accepted_route: entry.accepted_route,
                plan: entry.plan.clone(),
                feedback: entry.feedback.clone(),
                native_response: entry.native_response.clone(),
                frame_ref: Some(part_name.clone()),
            });
            metas.push(ObservationMeta::png(entry.width, entry.height, part_name));
            pngs.push(entry.png_bytes.clone());
        }

        (items, metas, pngs)
    }

    pub fn len(&self) -> usize {
        self.history.len()
    }

    pub fn is_empty(&self) -> bool {
        self.history.is_empty()
    }

    fn actions_equivalent(&self, prev: &AtomicAction, next: &AtomicAction) -> bool {
        if prev.kind != next.kind {
            return false;
        }
        match (prev.point, next.point) {
            (Some([px, py]), Some([nx, ny])) => {
                let dist = ((px - nx).powi(2) + (py - ny).powi(2)).sqrt();
                dist <= self.coord_epsilon
            }
            _ => prev.text == next.text && prev.key == next.key && prev.keys == next.keys,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click_plan(x: f32, y: f32) -> ActionPlan {
        ActionPlan {
            actions: vec![AtomicAction {
                kind: "click".to_string(),
                point: Some([x, y]),
                ..AtomicAction::default()
            }],
            ..ActionPlan::default()
        }
    }

    #[test]
    fn detects_same_frame_and_repeat_click_stalls() {
        let mut tracker = RoutingTracker::new(true);
        let frame_a = vec![100u8; 1000];

        let (r0, _) = tracker.evaluate_before_request(&frame_a, SkyCuaMode::SkycuaDual);
        assert!(!r0.stall_detected);
        tracker.record_executed_turn(
            0,
            1280,
            720,
            vec![1],
            frame_a.clone(),
            click_plan(0.5, 0.5),
            RouteName::Fast,
            String::new(),
        );

        let (r1, diff) = tracker.evaluate_before_request(&frame_a, SkyCuaMode::SkycuaDual);
        assert!(diff < DEFAULT_FRAME_DIFF_THRESHOLD);
        assert_eq!(r1.same_frame_count, 1);
        assert!(r1.stall_detected);

        tracker.record_executed_turn(
            1,
            1280,
            720,
            vec![2],
            frame_a,
            click_plan(0.505, 0.505),
            RouteName::Native,
            String::new(),
        );
        let frame_b = vec![200u8; 1000];
        let (r2, _) = tracker.evaluate_before_request(&frame_b, SkyCuaMode::SkycuaDual);
        assert_eq!(r2.same_frame_count, 0);
        assert_eq!(r2.repeat_action_count, 1);
        assert_eq!(r2.escalations_used, 1);
        assert!(r2.stall_detected);
    }

    #[test]
    fn caps_ring_buffer_at_nine_frames_and_aligns_wire_history() {
        let mut tracker = RoutingTracker::new(true);
        for step in 0..15u32 {
            let luma = vec![(step * 15) as u8; 64];
            tracker.record_executed_turn(
                step,
                1280,
                720,
                vec![step as u8],
                luma,
                click_plan(0.1, 0.1),
                RouteName::Fast,
                String::new(),
            );
        }
        let (items, metas, pngs) = tracker.build_wire_history();
        assert_eq!(items.len(), 9);
        assert_eq!(metas.len(), 9);
        assert_eq!(pngs.len(), 9);
        assert_eq!(items[0].step, 6);
        assert_eq!(items[0].frame_ref.as_deref(), Some("history_0"));
        assert_eq!(metas[8].image, "history_8");
    }

    #[test]
    fn omits_slow_cap_in_native_only_modes() {
        let mut tracker = RoutingTracker::new(true);
        let (r, _) = tracker.evaluate_before_request(&[0u8; 16], SkyCuaMode::NativeThink);
        assert_eq!(r.max_slow_steps_per_ep, 0);
        assert!(!r.verify_before_finish);
    }
}
