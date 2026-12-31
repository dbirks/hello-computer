//! Five-tool CUA router with pre- and post-resolution safety checks.

use std::{sync::Arc, time::Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    capture::FrameSource,
    config::CuaConfig,
    trace::{TraceKind, TraceRecorder},
    ui::{ConfirmDecision, ConfirmPrompt, PillStatus, PillUi},
};

use super::{
    atspi_match::{
        format_screen_summary, match_atspi_nodes, node_display_label, parse_nodes_from_app_state,
        AtspiMatch, AtspiNode, MissReason,
    },
    grounder::Grounder,
    mcp_client::McpTransport,
    safety::{ActKind, KillSwitch, SafetyGate, SafetyVerdict},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolOutcome {
    pub ok: bool,
    pub atspi_hit: bool,
    pub used_grounder: bool,
    pub payload: serde_json::Value,
}

impl ToolOutcome {
    pub fn compact_json(&self) -> String {
        self.payload.to_string()
    }

    fn new(ok: bool, atspi_hit: bool, used_grounder: bool, payload: Value) -> Self {
        Self {
            ok,
            atspi_hit,
            used_grounder,
            payload,
        }
    }

    fn failure(reason: &str, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        Self::new(
            false,
            false,
            false,
            json!({"ok": false, "reason": reason, "detail": detail}),
        )
    }

    fn invalid_args(detail: impl Into<String>) -> Self {
        Self::failure("invalid_args", detail)
    }

    fn aborted() -> Self {
        Self::new(
            false,
            false,
            false,
            json!({"ok": false, "reason": "aborted"}),
        )
    }
}

#[derive(Clone)]
pub struct CuaRouter {
    mcp: Arc<dyn McpTransport>,
    safety: SafetyGate,
    ui: Arc<dyn PillUi>,
    grounder: Option<Arc<dyn Grounder>>,
    frames: Option<Arc<dyn FrameSource>>,
    kill_switch: KillSwitch,
    trace: TraceRecorder,
    cfg: CuaConfig,
    confirm_timeout_secs: u64,
}

#[derive(Debug, Clone, Default)]
struct WindowInfo {
    window_id: Option<Value>,
    title: Option<String>,
    app_id: Option<String>,
    wm_class: Option<String>,
    terminal_command: Option<String>,
    terminal_cwd: Option<String>,
    tty: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct WindowScope {
    window_id: Option<Value>,
    title: Option<String>,
    app_identifier: Option<String>,
}

impl CuaRouter {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        mcp: Arc<dyn McpTransport>,
        safety: SafetyGate,
        ui: Arc<dyn PillUi>,
        grounder: Option<Arc<dyn Grounder>>,
        frames: Option<Arc<dyn FrameSource>>,
        kill_switch: KillSwitch,
        trace: TraceRecorder,
        cfg: CuaConfig,
        confirm_timeout_secs: u64,
    ) -> Self {
        Self {
            mcp,
            safety,
            ui,
            grounder,
            frames,
            kill_switch,
            trace,
            cfg,
            confirm_timeout_secs,
        }
    }

    pub async fn dispatch_tool(&self, tool_call_id: &str, name: &str, args: Value) -> ToolOutcome {
        let started = Instant::now();
        self.trace.record(TraceKind::ToolCallStart {
            tool_call_id: tool_call_id.to_owned(),
            tool: name.to_owned(),
            args_summary: args.to_string(),
        });

        let operation = async {
            match name {
                "act" => self.handle_act(args).await,
                "hotkey" => self.handle_hotkey(args).await,
                "focus_window" => self.handle_focus_window(args).await,
                "read_screen" => self.handle_read_screen(args).await,
                "stop_actions" => self.handle_stop_actions(),
                _ => ToolOutcome::failure("unknown_tool", format!("unsupported tool: {name}")),
            }
        };
        let outcome = if name == "stop_actions" {
            operation.await
        } else {
            let cancel = self.kill_switch.token();
            tokio::select! {
                _ = cancel.cancelled() => ToolOutcome::aborted(),
                outcome = operation => outcome,
            }
        };

        let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.trace.record(TraceKind::ToolCallEnd {
            tool_call_id: tool_call_id.to_owned(),
            tool: name.to_owned(),
            ok: outcome.ok,
            atspi_hit: outcome.atspi_hit,
            used_grounder: outcome.used_grounder,
            latency_ms,
            result_summary: outcome.compact_json(),
        });
        outcome
    }

    async fn enforce_verdict(
        &self,
        action_summary: &str,
        verdict: SafetyVerdict,
    ) -> Option<ToolOutcome> {
        match verdict {
            SafetyVerdict::Allow => None,
            SafetyVerdict::Deny { reason } => {
                self.trace.record(TraceKind::SafetyGate {
                    action: action_summary.to_owned(),
                    reason: reason.clone(),
                    decision: "denied".to_owned(),
                });
                Some(ToolOutcome::new(
                    false,
                    false,
                    false,
                    json!({
                        "ok": false,
                        "reason": "denied_by_safety",
                        "detail": reason
                    }),
                ))
            }
            SafetyVerdict::RequireConfirm { reason } => {
                self.ui.set_status(PillStatus::Confirm).await;
                let decision = self
                    .ui
                    .request_confirmation(ConfirmPrompt {
                        action_summary: action_summary.to_owned(),
                        reason: reason.clone(),
                        timeout_secs: self.confirm_timeout_secs,
                    })
                    .await;
                let decision_name = match decision {
                    ConfirmDecision::Approved => "approved",
                    ConfirmDecision::Denied => "denied",
                    ConfirmDecision::TimedOut => "timed_out",
                };
                self.trace.record(TraceKind::SafetyGate {
                    action: action_summary.to_owned(),
                    reason: reason.clone(),
                    decision: decision_name.to_owned(),
                });
                if decision == ConfirmDecision::Approved {
                    None
                } else {
                    Some(ToolOutcome::new(
                        false,
                        false,
                        false,
                        json!({
                            "ok": false,
                            "reason": "confirmation_denied",
                            "detail": reason
                        }),
                    ))
                }
            }
        }
    }

    async fn call_mcp(&self, name: &str, args: Value) -> Result<Value, ToolOutcome> {
        let call = self.mcp.call_tool(name, args);
        let cancel = self.kill_switch.token();
        let result = tokio::select! {
            _ = cancel.cancelled() => return Err(ToolOutcome::aborted()),
            result = call => result,
        };
        match result {
            Err(error) => {
                self.trace.record(TraceKind::Error {
                    stage: name.to_owned(),
                    message: "MCP transport call failed".to_owned(),
                });
                Err(ToolOutcome::failure("mcp_error", error.to_string()))
            }
            Ok(result) if result.is_error => {
                let detail = result.combined_text();
                self.trace.record(TraceKind::Error {
                    stage: name.to_owned(),
                    message: "MCP tool returned an error".to_owned(),
                });
                Err(ToolOutcome::failure(
                    "mcp_error",
                    if detail.is_empty() {
                        "MCP tool returned an error".to_owned()
                    } else {
                        detail
                    },
                ))
            }
            Ok(result) => {
                let parsed = result.parsed_json();
                let text = result.combined_text();
                Ok(parsed.unwrap_or(Value::String(text)))
            }
        }
    }

    async fn resolve_scope(&self, app: Option<&str>) -> Result<WindowScope, ToolOutcome> {
        match app {
            Some(app_query) => {
                let value = self.call_mcp("list_windows", json!({})).await?;
                let windows = parse_windows(&value);
                if let Some(window) = best_window(app_query, &windows) {
                    let window_id = window.window_id;
                    let app_identifier = if window_id.is_none() {
                        Some(app_query.to_owned())
                    } else {
                        None
                    };
                    Ok(WindowScope {
                        window_id,
                        title: window.title,
                        app_identifier,
                    })
                } else {
                    Ok(WindowScope {
                        app_identifier: Some(app_query.to_owned()),
                        ..WindowScope::default()
                    })
                }
            }
            None => {
                let value = self.call_mcp("focused_window", json!({})).await?;
                let window = window_info(&value);
                Ok(WindowScope {
                    window_id: window.window_id,
                    title: window.title,
                    app_identifier: None,
                })
            }
        }
    }

    async fn query_app_state(
        &self,
        scope: &WindowScope,
        interactive_only: Option<bool>,
    ) -> Result<(Option<String>, Option<String>, Vec<AtspiNode>), ToolOutcome> {
        let mut args = app_state_args(scope, interactive_only);
        let value = self.call_mcp("get_app_state", args.clone()).await?;
        let (snapshot_id, window_title, nodes) = parse_nodes_from_app_state(&value);
        if nodes.is_empty() && scope.window_id.is_some() {
            args["wake_page"] = json!(true);
            let value = self.call_mcp("get_app_state", args).await?;
            let (retry_snapshot, retry_title, retry_nodes) = parse_nodes_from_app_state(&value);
            return Ok((
                retry_snapshot.or(snapshot_id),
                retry_title.or(window_title),
                retry_nodes,
            ));
        }
        Ok((snapshot_id, window_title, nodes))
    }

    async fn handle_act(&self, args: Value) -> ToolOutcome {
        if self.kill_switch.is_triggered() {
            return ToolOutcome::aborted();
        }
        let target = match required_string_field(&args, "target") {
            Ok(target) => target,
            Err(error) => return ToolOutcome::invalid_args(error),
        };
        let action = match required_string_field(&args, "action") {
            Ok(action) => action,
            Err(error) => return ToolOutcome::invalid_args(error),
        };
        let kind = match act_kind(&action) {
            Some(kind) => kind,
            None => return ToolOutcome::invalid_args(format!("unsupported act action: {action}")),
        };
        let text = match optional_string_field(&args, "text") {
            Ok(text) => text,
            Err(error) => return ToolOutcome::invalid_args(error),
        };
        let app = match optional_string_field(&args, "app") {
            Ok(app) => app,
            Err(error) => return ToolOutcome::invalid_args(error),
        };
        if kind == ActKind::Type && text.is_none() {
            return ToolOutcome::invalid_args("`text` is required for type actions");
        }

        let pre_verdict = self.safety.check_act(kind, &target, text.as_deref());
        let pre_confirmed = matches!(&pre_verdict, SafetyVerdict::RequireConfirm { .. });
        if let Some(outcome) = self
            .enforce_verdict(&format!("{action} '{}'", target), pre_verdict)
            .await
        {
            return outcome;
        }
        if self.kill_switch.is_triggered() {
            return ToolOutcome::aborted();
        }

        let scope = match self.resolve_scope(app.as_deref()).await {
            Ok(scope) => scope,
            Err(outcome) => return outcome,
        };
        if self.kill_switch.is_triggered() {
            return ToolOutcome::aborted();
        }

        if matches!(kind, ActKind::ScrollUp | ActKind::ScrollDown) && is_page_target(&target) {
            let mut scroll_args = json!({
                "direction": if kind == ActKind::ScrollUp { "up" } else { "down" },
                "pages": 1
            });
            if let Some(window_id) = scope.window_id.as_ref() {
                scroll_args["window_id"] = window_id.clone();
            }
            if self.kill_switch.is_triggered() {
                return ToolOutcome::aborted();
            }
            return match self.call_mcp("scroll", scroll_args).await {
                Ok(_) => ToolOutcome::new(
                    true,
                    false,
                    false,
                    json!({
                        "ok": true,
                        "action": action,
                        "window": scope.title
                    }),
                ),
                Err(outcome) => outcome,
            };
        }

        let interactive_only = matches!(
            kind,
            ActKind::Click | ActKind::DoubleClick | ActKind::RightClick | ActKind::Type
        )
        .then_some(true);
        let (mut snapshot_id, state_window_title, nodes) =
            match self.query_app_state(&scope, interactive_only).await {
                Ok(state) => state,
                Err(outcome) => return outcome,
            };
        let mut window_title = state_window_title.or_else(|| scope.title.clone());
        if self.kill_switch.is_triggered() {
            return ToolOutcome::aborted();
        }

        let mut snapshot_nodes = nodes;
        let mut matched =
            match_atspi_nodes(&snapshot_nodes, &target, self.cfg.atspi_match_threshold);
        if matches!(matched, AtspiMatch::Miss(MissReason::LowConfidence))
            && !self.kill_switch.is_triggered()
        {
            // Give brief UI transitions (e.g. Gtk.Stack, SPA modals) one settle retry.
            let cancel = self.kill_switch.token();
            tokio::select! {
                _ = cancel.cancelled() => return ToolOutcome::aborted(),
                _ = tokio::time::sleep(std::time::Duration::from_millis(250)) => {}
            }
            if let Ok((retry_snap, retry_title, retry_nodes)) =
                self.query_app_state(&scope, interactive_only).await
            {
                let retry_match =
                    match_atspi_nodes(&retry_nodes, &target, self.cfg.atspi_match_threshold);
                snapshot_nodes = retry_nodes;
                if !matches!(retry_match, AtspiMatch::Miss(_)) {
                    snapshot_id = retry_snap;
                    window_title = retry_title.or(window_title);
                    matched = retry_match;
                }
            }
        }

        match matched {
            AtspiMatch::Unique { node, .. } => {
                let resolved_label = resolved_safety_label(&node);
                let verdict = self
                    .safety
                    .check_act(kind, &resolved_label, text.as_deref());
                // Resolved labels can contain an action noun rather than the
                // verb recognized by SafetyGate (for example, Subscription).
                // Probe the corresponding verb too, without weakening an
                // existing deny or confirmation verdict.
                let verdict = if verdict == SafetyVerdict::Allow {
                    let probe = resolved_safety_probe(&resolved_label);
                    if probe == resolved_label {
                        verdict
                    } else {
                        self.safety.check_act(kind, &probe, text.as_deref())
                    }
                } else {
                    verdict
                };
                // A pre-resolution approval covers the same resolved label, but
                // never suppresses a new deny or a confirmation for a different
                // resolved action.
                let already_confirmed = pre_confirmed
                    && resolved_label == target
                    && matches!(&verdict, SafetyVerdict::RequireConfirm { .. });
                if !already_confirmed {
                    if let Some(mut outcome) = self
                        .enforce_verdict(&format!("{action} '{}'", resolved_label), verdict)
                        .await
                    {
                        outcome.atspi_hit = true;
                        return outcome;
                    }
                }
                if self.kill_switch.is_triggered() {
                    return ToolOutcome::aborted();
                }

                let (mcp_tool, mut action_args) = match action.as_str() {
                    "click" => (
                        "click",
                        json!({
                            "element_index": node.index,
                            "button": "left",
                            "click_count": 1
                        }),
                    ),
                    "double_click" => (
                        "click",
                        json!({
                            "element_index": node.index,
                            "button": "left",
                            "click_count": 2
                        }),
                    ),
                    "right_click" => (
                        "click",
                        json!({
                            "element_index": node.index,
                            "button": "right",
                            "click_count": 1
                        }),
                    ),
                    "type" => (
                        "type_text",
                        json!({
                            "text": text.as_deref().unwrap_or(""),
                            "element_index": node.index,
                            "paste_fallback": true
                        }),
                    ),
                    "scroll_up" | "scroll_down" => (
                        "scroll",
                        json!({
                            "direction": if kind == ActKind::ScrollUp { "up" } else { "down" },
                            "element_index": node.index,
                            "pages": 1
                        }),
                    ),
                    _ => return ToolOutcome::invalid_args("unsupported act action"),
                };
                if let Some(snapshot_id) = snapshot_id.as_deref() {
                    action_args["snapshot_id"] = json!(snapshot_id);
                }
                if let Some(window_id) = scope.window_id.as_ref() {
                    action_args["window_id"] = window_id.clone();
                }

                match self.call_mcp(mcp_tool, action_args).await {
                    Ok(mut resp) => {
                        // Chrome <input> nodes do not expose AT-SPI EditableText, so computer-use-linux
                        // returns background.delivered = false; fall back to click + foreground focus typing.
                        if mcp_tool == "type_text"
                            && resp
                                .get("background")
                                .and_then(|b| b.get("delivered"))
                                .and_then(Value::as_bool)
                                == Some(false)
                        {
                            let mut click_args = json!({
                                "element_index": node.index,
                                "button": "left",
                                "click_count": 1
                            });
                            if let Some(snapshot_id) = snapshot_id.as_deref() {
                                click_args["snapshot_id"] = json!(snapshot_id);
                            }
                            if let Some(window_id) = scope.window_id.as_ref() {
                                click_args["window_id"] = window_id.clone();
                            }
                            let _ = self.call_mcp("click", click_args).await;
                            let mut fg_args = json!({
                                "text": text.as_deref().unwrap_or(""),
                                "delivery": "focus",
                                "paste_fallback": true
                            });
                            if let Some(window_id) = scope.window_id.as_ref() {
                                fg_args["window_id"] = window_id.clone();
                            }
                            match self.call_mcp("type_text", fg_args).await {
                                Ok(fg_resp) => resp = fg_resp,
                                Err(outcome) => return outcome,
                            }
                        }
                        let _ = resp;
                        ToolOutcome::new(
                            true,
                            true,
                            false,
                            json!({
                                "ok": true,
                                "matched": format!(
                                    "{} '{}'",
                                    node.role,
                                    node_display_label(&node)
                                ),
                                "window": window_title
                            }),
                        )
                    }
                    Err(mut outcome) => {
                        outcome.atspi_hit = true;
                        outcome
                    }
                }
            }
            AtspiMatch::Ambiguous(candidates) => {
                let labels = candidates
                    .iter()
                    .take(4)
                    .map(node_display_label)
                    .collect::<Vec<_>>();
                let available = visible_interactive_labels(&snapshot_nodes, &target, 8);
                let mut payload = json!({
                    "ok": false,
                    "reason": "ambiguous",
                    "candidates": labels
                });
                if !available.is_empty() {
                    payload["available"] = json!(available);
                    payload["hint"] = json!(
                        "Retry act() with an exact label from available, or call read_screen"
                    );
                }
                ToolOutcome::new(false, false, false, payload)
            }
            AtspiMatch::Miss(miss_reason) => {
                self.handle_miss(miss_reason, &target, &action, &scope, &snapshot_nodes)
                    .await
            }
        }
    }

    async fn handle_miss(
        &self,
        miss_reason: MissReason,
        target: &str,
        action: &str,
        scope: &WindowScope,
        nodes: &[AtspiNode],
    ) -> ToolOutcome {
        if let (Some(grounder), Some(frames)) = (self.grounder.as_ref(), self.frames.as_ref()) {
            if let Some(frame) = frames.latest_full_res().await {
                if let Ok(Some(point)) = grounder.locate(&frame, target).await {
                    if self.kill_switch.is_triggered() {
                        return ToolOutcome::aborted();
                    }
                    let (button, click_count) = match action {
                        "right_click" => ("right", 1),
                        "double_click" => ("left", 2),
                        _ => ("left", 1),
                    };
                    let mut click_args = json!({
                        "x": point.x,
                        "y": point.y,
                        "button": button,
                        "click_count": click_count
                    });
                    if let Some(window_id) = scope.window_id.as_ref() {
                        click_args["window_id"] = window_id.clone();
                    }
                    return match self.call_mcp("click", click_args).await {
                        Ok(_) => ToolOutcome::new(
                            true,
                            false,
                            true,
                            json!({
                                "ok": true,
                                "matched": "grounder",
                                "x": point.x,
                                "y": point.y
                            }),
                        ),
                        Err(mut outcome) => {
                            outcome.used_grounder = true;
                            outcome
                        }
                    };
                }
            }
        }

        let mut payload = json!({
            "ok": false,
            "reason": "not_in_atspi",
            "miss_detail": miss_reason,
            "hint": "Try a hotkey, scroll, or exact visible button label"
        });
        if miss_reason != MissReason::CanvasDetected {
            let available = visible_interactive_labels(nodes, target, 8);
            if !available.is_empty() {
                payload["available"] = json!(available);
                payload["hint"] =
                    json!("Retry act() with an exact label from available, or use a hotkey/scroll");
            }
        }
        ToolOutcome::new(false, false, false, payload)
    }

    async fn handle_hotkey(&self, args: Value) -> ToolOutcome {
        if self.kill_switch.is_triggered() {
            return ToolOutcome::aborted();
        }
        let keys = match required_string_field(&args, "keys") {
            Ok(keys) => keys,
            Err(error) => return ToolOutcome::invalid_args(error),
        };
        let verdict = self.safety.check_hotkey(&keys, None);
        if let Some(outcome) = self
            .enforce_verdict(&format!("hotkey '{keys}'"), verdict)
            .await
        {
            return outcome;
        }
        if self.kill_switch.is_triggered() {
            return ToolOutcome::aborted();
        }
        match self.call_mcp("press_key", json!({"key": keys})).await {
            Ok(_) => ToolOutcome::new(true, false, false, json!({"ok": true, "keys": keys})),
            Err(outcome) => outcome,
        }
    }

    async fn handle_focus_window(&self, args: Value) -> ToolOutcome {
        if self.kill_switch.is_triggered() {
            return ToolOutcome::aborted();
        }
        let query = match required_string_field(&args, "query") {
            Ok(query) => query,
            Err(error) => return ToolOutcome::invalid_args(error),
        };
        let verdict = self.safety.check_act(ActKind::Click, &query, None);
        if let Some(outcome) = self
            .enforce_verdict(&format!("focus_window '{}'", query), verdict)
            .await
        {
            return outcome;
        }
        if self.kill_switch.is_triggered() {
            return ToolOutcome::aborted();
        }
        let value = match self.call_mcp("list_windows", json!({})).await {
            Ok(value) => value,
            Err(outcome) => return outcome,
        };
        let windows = parse_windows(&value);
        let Some(best) = best_window(&query, &windows) else {
            return window_not_found(&windows);
        };
        let Some(window_id) = best.window_id.clone() else {
            return window_not_found(&windows);
        };
        if self.kill_switch.is_triggered() {
            return ToolOutcome::aborted();
        }
        match self
            .call_mcp("activate_window", json!({"window_id": window_id}))
            .await
        {
            Ok(_) => ToolOutcome::new(
                true,
                false,
                false,
                json!({
                    "ok": true,
                    "window": best.title.unwrap_or(query)
                }),
            ),
            Err(outcome) => outcome,
        }
    }

    async fn handle_read_screen(&self, args: Value) -> ToolOutcome {
        let scope_name = match required_string_field(&args, "scope") {
            Ok(scope) => scope,
            Err(error) => return ToolOutcome::invalid_args(error),
        };
        if !matches!(
            scope_name.as_str(),
            "focused_window" | "active_text" | "elements"
        ) {
            return ToolOutcome::invalid_args(format!(
                "unsupported read_screen scope: {scope_name}"
            ));
        }
        let filter = match optional_string_field(&args, "filter") {
            Ok(filter) => filter,
            Err(error) => return ToolOutcome::invalid_args(error),
        };
        let focused = match self.call_mcp("focused_window", json!({})).await {
            Ok(value) => value,
            Err(outcome) => return outcome,
        };
        let focused = window_info(&focused);
        let scope = WindowScope {
            window_id: focused.window_id,
            title: focused.title,
            app_identifier: None,
        };
        let interactive_only = scope_name == "elements";
        let value = match self
            .call_mcp(
                "get_app_state",
                app_state_args(&scope, Some(interactive_only)),
            )
            .await
        {
            Ok(value) => value,
            Err(outcome) => return outcome,
        };
        let (_, state_window_title, nodes) = parse_nodes_from_app_state(&value);
        let window_title = state_window_title.or(scope.title);
        let summary = format_screen_summary(
            &nodes,
            interactive_only,
            filter.as_deref(),
            self.cfg.read_screen_max_chars.min(400),
        );
        ToolOutcome::new(
            true,
            false,
            false,
            json!({
                "ok": true,
                "window": window_title,
                "content": summary
            }),
        )
    }

    fn handle_stop_actions(&self) -> ToolOutcome {
        self.kill_switch.trigger("stop_actions_tool");
        self.trace.record(TraceKind::KillSwitch {
            reason: "stop_actions_tool".to_owned(),
        });
        ToolOutcome::new(true, false, false, json!({"ok": true, "stopped": true}))
    }
}

fn required_string_field(args: &Value, key: &str) -> Result<String, String> {
    match args.get(key) {
        Some(Value::String(value)) => Ok(value.clone()),
        _ => Err(format!("`{key}` must be a string")),
    }
}

fn optional_string_field(args: &Value, key: &str) -> Result<Option<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        _ => Err(format!("`{key}` must be a string")),
    }
}

fn act_kind(action: &str) -> Option<ActKind> {
    match action {
        "click" => Some(ActKind::Click),
        "double_click" => Some(ActKind::DoubleClick),
        "right_click" => Some(ActKind::RightClick),
        "type" => Some(ActKind::Type),
        "scroll_up" => Some(ActKind::ScrollUp),
        "scroll_down" => Some(ActKind::ScrollDown),
        _ => None,
    }
}

fn is_page_target(target: &str) -> bool {
    target.trim().is_empty()
        || matches!(
            target.trim().to_ascii_lowercase().as_str(),
            "page" | "window" | "screen"
        )
}

fn resolved_safety_label(node: &AtspiNode) -> String {
    let mut parts = vec![node_display_label(node)];
    for value in [node.text.as_deref(), node.description.as_deref()] {
        if let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) {
            if !parts.iter().any(|part| part == value) {
                parts.push(value.to_owned());
            }
        }
    }
    parts.join(" ")
}

fn resolved_safety_probe(label: &str) -> String {
    let mut changed = false;
    let probe = label
        .split(|character: char| !character.is_ascii_alphanumeric())
        .map(|word| {
            if word.eq_ignore_ascii_case("subscription") {
                changed = true;
                "subscribe"
            } else if word.eq_ignore_ascii_case("unsubscription") {
                changed = true;
                "unsubscribe"
            } else {
                word
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    if changed {
        probe
    } else {
        label.to_owned()
    }
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn window_info(value: &Value) -> WindowInfo {
    let object = value
        .get("window")
        .or_else(|| value.get("focused_window"))
        .unwrap_or(value);
    if !object.is_object() {
        return WindowInfo::default();
    }
    let window_id = object
        .get("window_id")
        .or_else(|| object.get("id"))
        .filter(|value| !value.is_null())
        .cloned();
    let terminal = object.get("terminal");
    let active_proc = terminal.and_then(|t| t.get("active_process"));
    let terminal_command = string_field(object, "terminal_command")
        .or_else(|| active_proc.and_then(|p| string_field(p, "command_line")))
        .or_else(|| active_proc.and_then(|p| string_field(p, "command_name")));
    let terminal_cwd = string_field(object, "terminal_cwd")
        .or_else(|| active_proc.and_then(|p| string_field(p, "cwd")));
    let tty = string_field(object, "tty").or_else(|| terminal.and_then(|t| string_field(t, "tty")));
    WindowInfo {
        window_id,
        title: string_field(object, "title"),
        app_id: string_field(object, "app_id"),
        wm_class: string_field(object, "wm_class"),
        terminal_command,
        terminal_cwd,
        tty,
    }
}

fn parse_windows(value: &Value) -> Vec<WindowInfo> {
    let values = value
        .as_array()
        .or_else(|| value.get("windows").and_then(Value::as_array));
    values
        .map(|values| values.iter().map(window_info).collect())
        .unwrap_or_default()
}

fn window_score(query: &str, window: &WindowInfo) -> f32 {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return 0.0;
    }
    let fields = [
        (1.0, window.title.as_deref()),
        (0.95, window.app_id.as_deref()),
        (0.9, window.wm_class.as_deref()),
        (0.98, window.terminal_command.as_deref()),
        (0.75, window.terminal_cwd.as_deref()),
        (0.65, window.tty.as_deref()),
    ];
    let mut best = 0.0_f32;
    for (weight, field) in fields {
        if let Some(field) = field {
            let field = field.to_lowercase();
            if field == query {
                best = best.max(weight);
            } else if field.contains(&query) {
                best = best.max(weight * 0.8);
            }
        }
    }
    best
}

fn best_window(query: &str, windows: &[WindowInfo]) -> Option<WindowInfo> {
    let mut best: Option<(f32, WindowInfo)> = None;
    for window in windows {
        let score = window_score(query, window);
        let replace = match best.as_ref() {
            Some((best_score, _)) => score > *best_score,
            None => score > 0.0,
        };
        if replace {
            best = Some((score, window.clone()));
        }
    }
    best.map(|(_, window)| window)
}

fn window_not_found(windows: &[WindowInfo]) -> ToolOutcome {
    let titles = windows
        .iter()
        .filter_map(|window| window.title.clone())
        .take(5)
        .collect::<Vec<_>>();
    ToolOutcome::new(
        false,
        false,
        false,
        json!({"ok": false, "reason": "window_not_found", "windows": titles}),
    )
}

fn app_state_args(scope: &WindowScope, interactive_only: Option<bool>) -> Value {
    let mut args = json!({
        "include_screenshot": false,
        "tree_detail": "minimal"
    });
    if let Some(window_id) = scope.window_id.as_ref() {
        args["window_id"] = window_id.clone();
    }
    if let Some(title) = scope.title.as_ref() {
        args["title"] = json!(title);
    }
    if let Some(app_identifier) = scope.app_identifier.as_ref() {
        args["app_name_or_bundle_identifier"] = json!(app_identifier);
    }
    if let Some(interactive_only) = interactive_only {
        args["interactive_only"] = json!(interactive_only);
    }
    args
}

fn informative_tokens(text: &str) -> Vec<String> {
    const STOPWORDS: &[&str] = &[
        "the", "and", "for", "with", "from", "into", "button", "icon", "link", "bar", "box",
        "field", "window", "modal", "dialog", "panel", "top", "bottom", "left", "right", "corner",
        "center", "click", "press", "type", "open",
    ];
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter(|part| part.len() >= 3)
        .map(|part| part.to_ascii_lowercase())
        .filter(|token| !STOPWORDS.contains(&token.as_str()))
        .collect()
}

fn is_browser_chrome_label(label: &str) -> bool {
    matches!(
        label.to_ascii_lowercase().as_str(),
        "back"
            | "forward"
            | "reload"
            | "new tab"
            | "minimize"
            | "maximize"
            | "restore"
            | "close"
            | "chrome"
            | "customize and control google chrome"
            | "view site information"
            | "bookmark this tab"
            | "address and search bar"
            | "search tabs"
            | "you"
    )
}

fn visible_interactive_labels(nodes: &[AtspiNode], target: &str, max_items: usize) -> Vec<String> {
    let target_tokens = informative_tokens(target);
    let mut seen = std::collections::HashSet::new();
    let mut ranked: Vec<(usize, bool, usize, String)> = Vec::new();

    for (order, node) in nodes.iter().enumerate() {
        if node
            .states
            .iter()
            .any(|s| s.eq_ignore_ascii_case("hidden") || s.eq_ignore_ascii_case("defunct"))
        {
            continue;
        }
        if let Some(bounds) = &node.bounds {
            if bounds.width <= 0 || bounds.height <= 0 {
                continue;
            }
        }
        let label = node_display_label(node);
        let trimmed = label.trim();
        if trimmed.is_empty() || trimmed.len() > 80 {
            continue;
        }
        let key = trimmed.to_ascii_lowercase();
        if !seen.insert(key) {
            continue;
        }
        let label_tokens = informative_tokens(trimmed);
        let overlap = target_tokens
            .iter()
            .filter(|tok| {
                label_tokens
                    .iter()
                    .any(|lt| lt == *tok || lt.contains(tok.as_str()))
            })
            .count();
        let is_chrome = is_browser_chrome_label(trimmed);
        ranked.push((overlap, !is_chrome, order, trimmed.to_owned()));
    }

    ranked.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    ranked
        .into_iter()
        .take(max_items)
        .map(|(_, _, _, label)| label)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        capture::{CapturedFrame, StaticFrameSource},
        config::SafetyConfig,
        cua::{
            grounder::{GroundedPoint, GrounderError},
            mcp_client::{McpError, McpToolResult, McpTransport, MockMcpClient},
        },
        ui::HeadlessPillUi,
    };

    struct MockGrounder {
        point: GroundedPoint,
    }

    #[async_trait::async_trait]
    impl Grounder for MockGrounder {
        async fn locate(
            &self,
            _frame: &CapturedFrame,
            _target: &str,
        ) -> Result<Option<GroundedPoint>, GrounderError> {
            Ok(Some(self.point))
        }
    }

    struct PendingMcpClient {
        started: Arc<tokio::sync::Notify>,
    }

    #[async_trait::async_trait]
    impl McpTransport for PendingMcpClient {
        async fn call_tool(&self, _name: &str, _args: Value) -> Result<McpToolResult, McpError> {
            self.started.notify_one();
            std::future::pending::<()>().await;
            Ok(McpToolResult::default())
        }
    }

    fn test_router(
        mcp: Arc<MockMcpClient>,
        decision: ConfirmDecision,
        grounder: Option<Arc<dyn Grounder>>,
        frames: Option<Arc<dyn FrameSource>>,
        kill_switch: KillSwitch,
    ) -> CuaRouter {
        let ui = Arc::new(HeadlessPillUi::new(decision));
        CuaRouter::new(
            mcp,
            SafetyGate::new(SafetyConfig::default()).unwrap(),
            ui,
            grounder,
            frames,
            kill_switch,
            TraceRecorder::noop(),
            CuaConfig::default(),
            1,
        )
    }

    fn queue_state(mcp: &MockMcpClient, nodes: Value) {
        mcp.push_json_response(
            "focused_window",
            json!({"window_id": "w1", "title": "Settings"}),
        );
        mcp.push_json_response(
            "get_app_state",
            json!({
                "snapshot_id": "snap-1",
                "window": {"title": "Settings"},
                "accessibility_tree": {"nodes": nodes}
            }),
        );
    }

    fn click_calls(mcp: &MockMcpClient) -> Vec<(String, Value)> {
        mcp.calls()
            .into_iter()
            .filter(|(name, _)| name == "click")
            .collect()
    }

    #[tokio::test]
    async fn exact_and_fuzzy_atspi_clicks_use_node_identity() {
        let mcp = Arc::new(MockMcpClient::new());
        let nodes = json!([
            {"index": 12, "role": "push button", "name": "Submit"},
            {"index": 13, "role": "toggle button", "name": "Enable Dark Mode"}
        ]);
        queue_state(&mcp, nodes.clone());
        queue_state(&mcp, nodes);
        mcp.push_json_response("click", json!({"ok": true}));
        mcp.push_json_response("click", json!({"ok": true}));
        let router = test_router(
            Arc::clone(&mcp),
            ConfirmDecision::Approved,
            None,
            None,
            KillSwitch::new(),
        );

        let exact = router
            .dispatch_tool(
                "exact",
                "act",
                json!({"target": "Submit", "action": "click"}),
            )
            .await;
        assert!(exact.ok);
        assert!(exact.atspi_hit);
        let fuzzy = router
            .dispatch_tool(
                "fuzzy",
                "act",
                json!({"target": "Enable Dark Mode toggle", "action": "click"}),
            )
            .await;
        assert!(fuzzy.ok);
        assert!(fuzzy.atspi_hit);

        let calls = click_calls(&mcp);
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].1["element_index"], json!(12));
        assert_eq!(calls[0].1["snapshot_id"], json!("snap-1"));
        assert_eq!(calls[1].1["element_index"], json!(13));
        assert_eq!(calls[1].1["snapshot_id"], json!("snap-1"));
    }

    #[tokio::test]
    async fn post_resolution_gate_catches_cancel_subscription() {
        let mcp = Arc::new(MockMcpClient::new());
        queue_state(
            &mcp,
            json!([{
                "index": 7,
                "role": "push button",
                "name": "Cancel",
                "description": "Cancel Subscription"
            }]),
        );
        let router = test_router(
            Arc::clone(&mcp),
            ConfirmDecision::Denied,
            None,
            None,
            KillSwitch::new(),
        );
        let outcome = router
            .dispatch_tool(
                "post-gate",
                "act",
                json!({"target": "Cancel", "action": "click"}),
            )
            .await;
        assert!(!outcome.ok);
        assert_eq!(outcome.payload["reason"], json!("confirmation_denied"));
        assert!(click_calls(&mcp).is_empty());
    }

    #[tokio::test]
    async fn pre_resolution_gate_blocks_before_any_mcp_call() {
        let mcp = Arc::new(MockMcpClient::new());
        let router = test_router(
            Arc::clone(&mcp),
            ConfirmDecision::Denied,
            None,
            None,
            KillSwitch::new(),
        );
        let delete = router
            .dispatch_tool(
                "delete",
                "act",
                json!({"target": "Delete Account", "action": "click"}),
            )
            .await;
        assert!(!delete.ok);
        assert_eq!(delete.payload["reason"], json!("confirmation_denied"));
        let hotkey = router
            .dispatch_tool("f12", "hotkey", json!({"keys": "F12"}))
            .await;
        assert!(!hotkey.ok);
        assert_eq!(hotkey.payload["reason"], json!("confirmation_denied"));
        assert!(mcp.calls().is_empty());
    }

    #[tokio::test]
    async fn ambiguous_match_returns_candidates() {
        let mcp = Arc::new(MockMcpClient::new());
        queue_state(
            &mcp,
            json!([
                {"index": 1, "role": "button", "name": "Save Draft"},
                {"index": 2, "role": "button", "name": "Save As"}
            ]),
        );
        let router = test_router(
            Arc::clone(&mcp),
            ConfirmDecision::Denied,
            None,
            None,
            KillSwitch::new(),
        );
        let outcome = router
            .dispatch_tool(
                "ambiguous",
                "act",
                json!({"target": "Save", "action": "click"}),
            )
            .await;
        assert!(!outcome.ok);
        assert_eq!(outcome.payload["reason"], json!("ambiguous"));
        let candidates = outcome.payload["candidates"].as_array().unwrap();
        assert_eq!(candidates.len(), 2);
        assert!(click_calls(&mcp).is_empty());
    }

    #[tokio::test]
    async fn canvas_miss_without_grounder_reports_structured_reason() {
        let mcp = Arc::new(MockMcpClient::new());
        queue_state(
            &mcp,
            json!([{"index": 1, "role": "canvas", "name": "Drawing"}]),
        );
        let router = test_router(
            Arc::clone(&mcp),
            ConfirmDecision::Denied,
            None,
            None,
            KillSwitch::new(),
        );
        let outcome = router
            .dispatch_tool(
                "canvas-miss",
                "act",
                json!({"target": "unlabelled icon", "action": "click"}),
            )
            .await;
        assert!(!outcome.ok);
        assert_eq!(outcome.payload["reason"], json!("not_in_atspi"));
        assert_eq!(outcome.payload["miss_detail"], json!("canvas_detected"));
    }

    #[tokio::test]
    async fn grounder_fallback_clicks_grounded_pixels() {
        let mcp = Arc::new(MockMcpClient::new());
        queue_state(
            &mcp,
            json!([{"index": 1, "role": "canvas", "name": "Drawing"}]),
        );
        mcp.push_json_response("click", json!({"ok": true}));
        let grounder: Arc<dyn Grounder> = Arc::new(MockGrounder {
            point: GroundedPoint { x: 42, y: 84 },
        });
        let frames: Arc<dyn FrameSource> = Arc::new(StaticFrameSource::blank(800, 600));
        let router = test_router(
            Arc::clone(&mcp),
            ConfirmDecision::Denied,
            Some(grounder),
            Some(frames),
            KillSwitch::new(),
        );
        let outcome = router
            .dispatch_tool(
                "grounded",
                "act",
                json!({"target": "canvas icon", "action": "click"}),
            )
            .await;
        assert!(outcome.ok);
        assert!(!outcome.atspi_hit);
        assert!(outcome.used_grounder);
        assert_eq!(outcome.payload["x"], json!(42));
        assert_eq!(outcome.payload["y"], json!(84));
        let calls = click_calls(&mcp);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].1["x"], json!(42));
        assert_eq!(calls[0].1["y"], json!(84));
    }

    #[tokio::test]
    async fn focus_window_matches_title_and_terminal_command() {
        let mcp = Arc::new(MockMcpClient::new());
        let windows = json!({"windows": [
            {"window_id": "w1", "title": "Editor", "app_id": "code"},
            {"window_id": "w2", "title": "Terminal", "terminal_command": "pytest"}
        ]});
        mcp.push_json_response("list_windows", windows.clone());
        mcp.push_json_response("list_windows", windows);
        mcp.push_json_response("activate_window", json!({"ok": true}));
        mcp.push_json_response("activate_window", json!({"ok": true}));
        let router = test_router(
            Arc::clone(&mcp),
            ConfirmDecision::Denied,
            None,
            None,
            KillSwitch::new(),
        );
        let by_title = router
            .dispatch_tool("title", "focus_window", json!({"query": "Editor"}))
            .await;
        assert!(by_title.ok);
        assert_eq!(by_title.payload["window"], json!("Editor"));
        let by_terminal = router
            .dispatch_tool("terminal", "focus_window", json!({"query": "pytest"}))
            .await;
        assert!(by_terminal.ok);
        assert_eq!(by_terminal.payload["window"], json!("Terminal"));
        let activations = mcp
            .calls()
            .into_iter()
            .filter(|(name, _)| name == "activate_window")
            .collect::<Vec<_>>();
        assert_eq!(activations[0].1["window_id"], json!("w1"));
        assert_eq!(activations[1].1["window_id"], json!("w2"));
    }

    #[tokio::test]
    async fn read_screen_filters_and_enforces_char_cap() {
        let mcp = Arc::new(MockMcpClient::new());
        let nodes = (0..60)
            .map(|index| json!({"index": index, "role": "button", "name": format!("Item {index}")}))
            .collect::<Vec<_>>();
        queue_state(&mcp, json!(nodes.clone()));
        queue_state(&mcp, json!(nodes));
        let router = test_router(
            Arc::clone(&mcp),
            ConfirmDecision::Denied,
            None,
            None,
            KillSwitch::new(),
        );
        let filtered = router
            .dispatch_tool(
                "filtered",
                "read_screen",
                json!({"scope": "elements", "filter": "Item 59"}),
            )
            .await;
        assert!(filtered.ok);
        assert_eq!(filtered.payload["content"], json!("[button] Item 59"));
        let capped = router
            .dispatch_tool("capped", "read_screen", json!({"scope": "elements"}))
            .await;
        assert!(capped.ok);
        let content = capped.payload["content"].as_str().unwrap();
        assert!(content.chars().count() <= 400);
        assert!(!content.is_empty());
    }

    #[tokio::test]
    async fn stop_actions_triggers_kill_switch_and_blocks_act() {
        let mcp = Arc::new(MockMcpClient::new());
        let kill_switch = KillSwitch::new();
        let router = test_router(
            Arc::clone(&mcp),
            ConfirmDecision::Denied,
            None,
            None,
            kill_switch.clone(),
        );
        let stopped = router
            .dispatch_tool("stop", "stop_actions", json!({}))
            .await;
        assert!(stopped.ok);
        assert!(kill_switch.is_triggered());
        let aborted = router
            .dispatch_tool(
                "after-stop",
                "act",
                json!({"target": "Submit", "action": "click"}),
            )
            .await;
        assert!(!aborted.ok);
        assert_eq!(aborted.payload["reason"], json!("aborted"));
        assert!(mcp.calls().is_empty());
    }

    #[tokio::test]
    async fn action_mappings_cover_clicks_type_and_scrolling() {
        let mcp = Arc::new(MockMcpClient::new());
        let nodes = json!([
            {"index": 1, "role": "button", "name": "Open"},
            {"index": 2, "role": "entry", "name": "Notes"},
            {"index": 3, "role": "scroll pane", "name": "Content"}
        ]);
        for _ in 0..4 {
            queue_state(&mcp, nodes.clone());
        }
        mcp.push_json_response("click", json!({"ok": true}));
        mcp.push_json_response("click", json!({"ok": true}));
        mcp.push_json_response("type_text", json!({"ok": true}));
        mcp.push_json_response("scroll", json!({"ok": true}));
        mcp.push_json_response(
            "focused_window",
            json!({"window_id": "w1", "title": "Settings"}),
        );
        mcp.push_json_response("scroll", json!({"ok": true}));
        let router = test_router(
            Arc::clone(&mcp),
            ConfirmDecision::Denied,
            None,
            None,
            KillSwitch::new(),
        );

        for (call_id, action) in [("double", "double_click"), ("right", "right_click")] {
            let outcome = router
                .dispatch_tool(call_id, "act", json!({"target": "Open", "action": action}))
                .await;
            assert!(outcome.ok);
        }
        let typed = router
            .dispatch_tool(
                "type",
                "act",
                json!({"target": "Notes", "action": "type", "text": "hello"}),
            )
            .await;
        assert!(typed.ok);
        let scrolled = router
            .dispatch_tool(
                "scroll-element",
                "act",
                json!({"target": "Content", "action": "scroll_down"}),
            )
            .await;
        assert!(scrolled.ok);
        let page = router
            .dispatch_tool(
                "scroll-page",
                "act",
                json!({"target": "page", "action": "scroll_up"}),
            )
            .await;
        assert!(page.ok);

        let calls = mcp.calls();
        let clicks = calls
            .iter()
            .filter(|(name, _)| name == "click")
            .collect::<Vec<_>>();
        assert_eq!(clicks[0].1["click_count"], json!(2));
        assert_eq!(clicks[0].1["button"], json!("left"));
        assert_eq!(clicks[1].1["click_count"], json!(1));
        assert_eq!(clicks[1].1["button"], json!("right"));
        let type_call = calls.iter().find(|(name, _)| name == "type_text").unwrap();
        assert_eq!(type_call.1["text"], json!("hello"));
        assert_eq!(type_call.1["paste_fallback"], json!(true));
        let scrolls = calls
            .iter()
            .filter(|(name, _)| name == "scroll")
            .collect::<Vec<_>>();
        assert_eq!(scrolls[0].1["direction"], json!("down"));
        assert_eq!(scrolls[0].1["element_index"], json!(3));
        assert_eq!(scrolls[1].1["direction"], json!("up"));
        assert_eq!(scrolls[1].1["pages"], json!(1));
        assert!(scrolls[1].1.get("element_index").is_none());
    }

    #[tokio::test]
    async fn app_scope_falls_back_and_retries_empty_window_tree() {
        let mcp = Arc::new(MockMcpClient::new());
        mcp.push_json_response(
            "list_windows",
            json!({"windows": [{"window_id": "w-app", "title": "Browser", "app_id": "browser"}]}),
        );
        mcp.push_json_response("list_windows", json!({"windows": []}));
        mcp.push_json_response(
            "get_app_state",
            json!({"snapshot_id": "empty", "accessibility_tree": {"nodes": []}}),
        );
        mcp.push_json_response(
            "get_app_state",
            json!({
                "snapshot_id": "wake-snapshot",
                "accessibility_tree": {"nodes": [{"index": 9, "role": "button", "name": "Open"}]}
            }),
        );
        mcp.push_json_response(
            "get_app_state",
            json!({
                "snapshot_id": "fallback-snapshot",
                "accessibility_tree": {"nodes": [{"index": 10, "role": "button", "name": "Open"}]}
            }),
        );
        mcp.push_json_response("click", json!({"ok": true}));
        mcp.push_json_response("click", json!({"ok": true}));
        let router = test_router(
            Arc::clone(&mcp),
            ConfirmDecision::Denied,
            None,
            None,
            KillSwitch::new(),
        );
        let scoped = router
            .dispatch_tool(
                "scoped",
                "act",
                json!({"target": "Open", "action": "click", "app": "browser"}),
            )
            .await;
        assert!(scoped.ok);
        let fallback = router
            .dispatch_tool(
                "fallback",
                "act",
                json!({"target": "Open", "action": "click", "app": "missing"}),
            )
            .await;
        assert!(fallback.ok);

        let calls = mcp.calls();
        let states = calls
            .iter()
            .filter(|(name, _)| name == "get_app_state")
            .collect::<Vec<_>>();
        assert_eq!(states.len(), 3);
        assert_eq!(states[0].1["window_id"], json!("w-app"));
        assert_eq!(states[1].1["wake_page"], json!(true));
        assert_eq!(
            states[2].1["app_name_or_bundle_identifier"],
            json!("missing")
        );
        assert!(states[2].1.get("wake_page").is_none());
        let clicks = click_calls(&mcp);
        assert_eq!(clicks[0].1["snapshot_id"], json!("wake-snapshot"));
        assert_eq!(clicks[0].1["window_id"], json!("w-app"));
        assert_eq!(clicks[1].1["snapshot_id"], json!("fallback-snapshot"));
    }

    #[tokio::test]
    async fn stop_actions_cancels_an_inflight_mcp_wait() {
        let started = Arc::new(tokio::sync::Notify::new());
        let pending = Arc::new(PendingMcpClient {
            started: Arc::clone(&started),
        });
        let kill_switch = KillSwitch::new();
        let router = Arc::new(CuaRouter::new(
            pending,
            SafetyGate::new(SafetyConfig::default()).unwrap(),
            Arc::new(HeadlessPillUi::default()),
            None,
            None,
            kill_switch,
            TraceRecorder::noop(),
            CuaConfig::default(),
            1,
        ));
        let act_router = Arc::clone(&router);
        let act_task = tokio::spawn(async move {
            act_router
                .dispatch_tool(
                    "inflight",
                    "act",
                    json!({"target": "Open", "action": "click"}),
                )
                .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(1), started.notified())
            .await
            .unwrap();
        let stopped = router
            .dispatch_tool("stop-inflight", "stop_actions", json!({}))
            .await;
        assert!(stopped.ok);
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(1), act_task)
            .await
            .unwrap()
            .unwrap();
        assert!(!outcome.ok);
        assert_eq!(outcome.payload["reason"], json!("aborted"));
    }
}
