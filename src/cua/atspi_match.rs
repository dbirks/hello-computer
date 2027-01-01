//! AT-SPI semantic tree parsing and fuzzy matching.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct AtspiBounds {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct AtspiNode {
    pub index: usize,
    pub role: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_text")]
    pub text: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "deserialize_string_vec")]
    pub states: Vec<String>,
    #[serde(default)]
    pub parent_index: Option<usize>,
    #[serde(default, deserialize_with = "deserialize_string_vec")]
    pub actions: Vec<String>,
    #[serde(default)]
    pub bounds: Option<AtspiBounds>,
}

/// Accept both MinimalNode's string and CompactNode's `{content: ...}` form.
fn deserialize_text<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(match value {
        Some(Value::String(text)) => Some(text),
        Some(Value::Object(mut object)) => match object.remove("content") {
            Some(Value::String(text)) => Some(text),
            _ => None,
        },
        _ => None,
    })
}

fn deserialize_string_vec<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let values = Option::<Vec<String>>::deserialize(deserializer)?;
    Ok(values.unwrap_or_default())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanonicalRole {
    Button,
    Input,
    Link,
    Checkbox,
    Tab,
    MenuItem,
    ListItem,
    Canvas,
    Text,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissReason {
    EmptySubtree,
    CanvasDetected,
    LowConfidence,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AtspiMatch {
    Unique { node: AtspiNode, score: f32 },
    Ambiguous(Vec<AtspiNode>),
    Miss(MissReason),
}

fn string_value(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_owned)
}

/// Extract the common `get_app_state` and `get_tree_page` payload shapes.
pub fn parse_nodes_from_app_state(
    value: &Value,
) -> (Option<String>, Option<String>, Vec<AtspiNode>) {
    let snapshot_id = string_value(value.get("snapshot_id"))
        .or_else(|| string_value(value.pointer("/accessibility_tree/snapshot_id")));
    let window_title = string_value(value.pointer("/window/title"))
        .or_else(|| string_value(value.get("title")))
        .or_else(|| string_value(value.pointer("/focused_window/title")));

    let node_values = value
        .pointer("/accessibility_tree/nodes")
        .and_then(Value::as_array)
        .or_else(|| value.get("accessibility_tree").and_then(Value::as_array))
        .or_else(|| value.get("nodes").and_then(Value::as_array));
    let nodes = match node_values {
        Some(values) => values
            .iter()
            .filter_map(|value| serde_json::from_value(value.clone()).ok())
            .collect(),
        None => Vec::new(),
    };

    (snapshot_id, window_title, nodes)
}

fn normalize_key(value: &str) -> String {
    value
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|character| character.to_ascii_lowercase())
        .collect()
}

pub fn canonical_role(role: &str) -> CanonicalRole {
    match normalize_key(role).as_str() {
        "pushbutton" | "button" | "togglebutton" | "menubutton" | "radiobutton" => {
            CanonicalRole::Button
        }
        "entry" | "textbox" | "textarea" | "passwordtext" | "spinbutton" | "combobox"
        | "search" => CanonicalRole::Input,
        "link" => CanonicalRole::Link,
        "checkbox" | "checkmenuitem" | "switch" => CanonicalRole::Checkbox,
        "pagetab" | "tab" => CanonicalRole::Tab,
        "menuitem" | "menu" => CanonicalRole::MenuItem,
        "listitem" | "treeitem" | "tablecell" => CanonicalRole::ListItem,
        "canvas" | "drawingarea" | "imagemap" => CanonicalRole::Canvas,
        "static" | "label" | "text" | "heading" | "paragraph" => CanonicalRole::Text,
        _ => CanonicalRole::Other,
    }
}

pub fn is_node_visible(node: &AtspiNode) -> bool {
    let hidden = node.states.iter().any(|state| {
        matches!(
            normalize_key(state).as_str(),
            "defunct" | "invisible" | "hidden" | "offscreen" | "notshowing"
        )
    });
    if hidden {
        return false;
    }

    match node.bounds.as_ref() {
        Some(bounds) => bounds.width > 0 && bounds.height > 0,
        None => true,
    }
}

pub fn node_display_label(node: &AtspiNode) -> String {
    let label = node
        .name
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            node.text
                .as_deref()
                .filter(|value| !value.trim().is_empty())
        })
        .or_else(|| {
            node.description
                .as_deref()
                .filter(|value| !value.trim().is_empty())
        });
    match label {
        Some(label) => label.to_owned(),
        None => node.role.clone(),
    }
}

fn has_click_action(node: &AtspiNode) -> bool {
    node.actions.iter().any(|action| {
        matches!(
            normalize_key(action).as_str(),
            "click" | "press" | "toggle" | "activate"
        )
    })
}

fn is_interactive_role(role: CanonicalRole) -> bool {
    matches!(
        role,
        CanonicalRole::Button
            | CanonicalRole::Link
            | CanonicalRole::Checkbox
            | CanonicalRole::Tab
            | CanonicalRole::MenuItem
            | CanonicalRole::Input
            | CanonicalRole::ListItem
    )
}

fn is_clickable(node: &AtspiNode) -> bool {
    is_interactive_role(canonical_role(&node.role)) || has_click_action(node)
}

fn is_clickable_ancestor(node: &AtspiNode) -> bool {
    matches!(
        canonical_role(&node.role),
        CanonicalRole::Button
            | CanonicalRole::Link
            | CanonicalRole::Checkbox
            | CanonicalRole::Tab
            | CanonicalRole::MenuItem
            | CanonicalRole::ListItem
    ) || has_click_action(node)
}

pub fn hoist_clickable_ancestor<'a>(
    nodes: &'a [AtspiNode],
    matched: &'a AtspiNode,
) -> &'a AtspiNode {
    if is_clickable(matched) {
        return matched;
    }

    let mut visited = HashSet::new();
    visited.insert(matched.index);
    let mut current = matched;
    for _ in 0..4 {
        let Some(parent_index) = current.parent_index else {
            break;
        };
        if !visited.insert(parent_index) {
            break;
        }
        let Some(parent) = nodes.iter().find(|node| node.index == parent_index) else {
            break;
        };
        if is_clickable_ancestor(parent) {
            return parent;
        }
        current = parent;
    }
    matched
}

fn normalized_tokens(value: &str) -> Vec<String> {
    value
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

fn content_tokens(value: &str) -> Vec<String> {
    const FILLER: &[&str] = &[
        "the", "of", "on", "in", "a", "an", "to", "for", "button", "icon", "bar", "modal",
        "dialog", "window", "box", "field", "link", "tab", "toggle", "text", "area",
    ];
    // Join hyphenated compounds ("pop-up" -> "popup", "sign-in" -> "signin")
    // before splitting on non-alphanumeric separators.
    let mut joined = String::with_capacity(value.len());
    let chars: Vec<char> = value.chars().collect();
    for (idx, &ch) in chars.iter().enumerate() {
        if ch == '-'
            && idx > 0
            && idx + 1 < chars.len()
            && chars[idx - 1].is_ascii_alphanumeric()
            && chars[idx + 1].is_ascii_alphanumeric()
        {
            continue;
        }
        joined.push(ch);
    }
    normalized_tokens(&joined)
        .into_iter()
        .filter(|tok| !FILLER.contains(&tok.as_str()))
        .collect()
}

fn role_cues(role: CanonicalRole) -> &'static [&'static str] {
    match role {
        CanonicalRole::Button => &[
            "push button",
            "radio button",
            "menu button",
            "toggle button",
            "toggle",
            "button",
        ],
        CanonicalRole::Input => &[
            "password text",
            "spin button",
            "combo box",
            "input",
            "entry",
            "search",
        ],
        CanonicalRole::Link => &["link"],
        CanonicalRole::Checkbox => &["check menu item", "check box", "checkbox", "switch"],
        CanonicalRole::Tab => &["page tab", "tab"],
        CanonicalRole::MenuItem => &["menu item", "menu"],
        CanonicalRole::ListItem => &["list item", "tree item", "table cell", "list", "item"],
        CanonicalRole::Canvas => &["drawing area", "image map", "canvas"],
        CanonicalRole::Text => &["paragraph", "heading", "static", "label", "text"],
        CanonicalRole::Other => &[],
    }
}

fn contains_token_sequence(haystack: &[String], needle: &[String]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn same_token_set(left: &[String], right: &[String]) -> bool {
    let left: HashSet<&str> = left.iter().map(String::as_str).collect();
    let right: HashSet<&str> = right.iter().map(String::as_str).collect();
    left == right
}

fn has_role_cue(target: &[String], role: CanonicalRole) -> bool {
    role_cues(role)
        .iter()
        .any(|cue| contains_token_sequence(target, &normalized_tokens(cue)))
}

/// Remove a trailing role cue only when it belongs to the node's role.
fn without_trailing_role_cue(target: &[String], role: CanonicalRole) -> &[String] {
    let mut strip_len = 0;
    for cue in role_cues(role) {
        let cue_tokens = normalized_tokens(cue);
        if cue_tokens.len() >= target.len() {
            continue;
        }
        let start = target.len() - cue_tokens.len();
        if target[start..] == cue_tokens[..] && cue_tokens.len() > strip_len {
            strip_len = cue_tokens.len();
        }
    }
    if strip_len == 0 {
        target
    } else {
        &target[..target.len() - strip_len]
    }
}

/// Score prefix and whole-word containment without confusing partial words
/// with token overlap matches.
fn containment_score(target: &[String], field: &[String]) -> f32 {
    if target.is_empty() || field.is_empty() {
        return 0.0;
    }

    if target.len() < field.len() && contains_token_sequence(field, target) {
        if field[..target.len()].eq(target) {
            return 0.88;
        }
        return 0.84;
    }
    if field.len() < target.len() && contains_token_sequence(target, field) {
        // Avoid letting a single generic word (e.g. "Close") dominate a much
        // longer descriptive target phrase ("breaking news bar close button").
        if field.len() == 1 && target.len() > 2 {
            let coverage = 1.0 / target.len() as f32;
            return (0.35 + 0.40 * coverage).min(0.75);
        }
        if target[..field.len()].eq(field) {
            return 0.80;
        }
        return 0.76;
    }

    let target_normalized = target.join(" ");
    let field_normalized = field.join(" ");
    if target_normalized.len() >= 3 && field_normalized.starts_with(&target_normalized) {
        let coverage = target_normalized.len() as f32 / field_normalized.len() as f32;
        return (0.76 + 0.12 * coverage).min(0.88);
    }
    if field_normalized.len() >= 3 && target_normalized.starts_with(&field_normalized) {
        let coverage = field_normalized.len() as f32 / target_normalized.len() as f32;
        return (0.76 + 0.08 * coverage).min(0.84);
    }
    0.0
}

fn overlap_score(target: &[String], field: &[String], role: CanonicalRole) -> f32 {
    let target_set: HashSet<&str> = target.iter().map(String::as_str).collect();
    let field_set: HashSet<&str> = field.iter().map(String::as_str).collect();
    let intersection = target_set.intersection(&field_set).count();
    if intersection == 0 {
        return 0.0;
    }

    let recall = intersection as f32 / target_set.len() as f32;
    let union = target_set.union(&field_set).count();
    let jaccard = intersection as f32 / union as f32;
    let role_bonus = if has_role_cue(target, role) {
        0.05
    } else {
        0.0
    };
    (0.75 * (recall + jaccard) / 2.0 + role_bonus).min(0.75)
}

fn score_field(
    field: Option<&str>,
    target: &[String],
    content_target: &[String],
    role: CanonicalRole,
    interactive: bool,
    exact_score: f32,
) -> f32 {
    let Some(field) = field else {
        return 0.0;
    };
    let field_tokens = normalized_tokens(field);
    if target.is_empty() || field_tokens.is_empty() {
        return 0.0;
    }

    if target.join(" ") == field_tokens.join(" ") {
        return exact_score;
    }
    if same_token_set(target, &field_tokens) {
        return 0.90;
    }
    let stripped_target = without_trailing_role_cue(target, role);
    if !stripped_target.is_empty() && same_token_set(stripped_target, &field_tokens) {
        return 0.90;
    }

    let mut best = containment_score(target, &field_tokens);
    if best == 0.0 {
        best = overlap_score(target, &field_tokens, role);
    }

    if interactive && !content_target.is_empty() {
        let content_field = content_tokens(field);
        if !content_field.is_empty() {
            let content_score = if same_token_set(content_target, &content_field) {
                0.89
            } else {
                let t_set: HashSet<&str> = content_target.iter().map(String::as_str).collect();
                let f_set: HashSet<&str> = content_field.iter().map(String::as_str).collect();
                let hits = t_set.intersection(&f_set).count();
                if hits >= 2 {
                    let recall = hits as f32 / t_set.len() as f32;
                    let precision = hits as f32 / f_set.len() as f32;
                    (0.90 * (recall + precision) / 2.0).min(0.84)
                } else {
                    0.0
                }
            };
            best = best.max(content_score);
        }
    }
    best
}

fn score_node(node: &AtspiNode, target: &[String], content_target: &[String]) -> f32 {
    let role = canonical_role(&node.role);
    let interactive = is_clickable(node);
    let name_score = score_field(
        node.name.as_deref(),
        target,
        content_target,
        role,
        interactive,
        1.0,
    );
    let text_score = score_field(
        node.text.as_deref(),
        target,
        content_target,
        role,
        interactive,
        0.95,
    );
    let description_score = score_field(
        node.description.as_deref(),
        target,
        content_target,
        role,
        interactive,
        0.92,
    );
    name_score.max(text_score).max(description_score)
}

pub fn match_atspi_nodes(nodes: &[AtspiNode], target: &str, threshold: f32) -> AtspiMatch {
    if nodes.is_empty() {
        return AtspiMatch::Miss(MissReason::EmptySubtree);
    }

    // Keep only visible nodes for both matching and ancestor lookup, so a
    // hidden ancestor can never become the returned click target.
    let visible_nodes: Vec<AtspiNode> = nodes
        .iter()
        .filter(|node| is_node_visible(node))
        .cloned()
        .collect();
    let target_tokens = normalized_tokens(target);
    let target_content = content_tokens(target);
    let mut deduplicated: HashMap<usize, (AtspiNode, f32)> = HashMap::new();

    for node in &visible_nodes {
        let score = score_node(node, &target_tokens, &target_content);
        let matched = hoist_clickable_ancestor(&visible_nodes, node);
        let entry = deduplicated
            .entry(matched.index)
            .or_insert_with(|| (matched.clone(), score));
        if score > entry.1 {
            *entry = (matched.clone(), score);
        }
    }

    let mut candidates: Vec<(AtspiNode, f32)> = deduplicated
        .into_values()
        .filter(|(_, score)| *score >= threshold)
        .collect();
    if candidates.is_empty() {
        let reason = if visible_nodes
            .iter()
            .any(|node| canonical_role(&node.role) == CanonicalRole::Canvas)
        {
            MissReason::CanvasDetected
        } else {
            MissReason::LowConfidence
        };
        return AtspiMatch::Miss(reason);
    }

    // Prefer interactive/clickable candidates over non-clickable static labels
    // when both match above threshold (GTK4 exposes child labels alongside buttons).
    if candidates.iter().any(|(node, _)| is_clickable(node)) {
        candidates.retain(|(node, _)| is_clickable(node));
    }

    candidates.sort_by(|(left_node, left_score), (right_node, right_score)| {
        right_score
            .total_cmp(left_score)
            .then_with(|| {
                let left_priority = u8::from(is_clickable(left_node));
                let right_priority = u8::from(is_clickable(right_node));
                right_priority.cmp(&left_priority)
            })
            .then_with(|| left_node.index.cmp(&right_node.index))
    });

    if candidates.len() >= 2 {
        let top1 = &candidates[0];
        let top2 = &candidates[1];
        if (top1.1 - top2.1) < 0.05 && top1.1 < 0.99 {
            return AtspiMatch::Ambiguous(
                candidates
                    .iter()
                    .take(4)
                    .map(|(node, _)| node.clone())
                    .collect(),
            );
        }
    }

    match candidates.first() {
        Some((node, score)) => AtspiMatch::Unique {
            node: node.clone(),
            score: *score,
        },
        None => AtspiMatch::Miss(MissReason::LowConfidence),
    }
}

pub fn format_screen_summary(
    nodes: &[AtspiNode],
    interactive_only: bool,
    filter: Option<&str>,
    max_chars: usize,
) -> String {
    let filter = filter.map(str::to_lowercase);
    let mut lines = Vec::new();

    for node in nodes {
        if !is_node_visible(node) || (interactive_only && !is_clickable(node)) {
            continue;
        }
        let label = node_display_label(node);
        let label = label.trim();
        if label.is_empty() {
            continue;
        }
        let line = format!("[{}] {}", node.role, label);
        if let Some(filter) = filter.as_deref() {
            if !line.to_lowercase().contains(filter) {
                continue;
            }
        }
        if lines.last().map(String::as_str) == Some(line.as_str()) {
            continue;
        }
        lines.push(line);
    }

    lines.join("\n").chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(index: usize, role: &str, name: Option<&str>) -> AtspiNode {
        AtspiNode {
            index,
            role: role.to_owned(),
            name: name.map(str::to_owned),
            text: None,
            description: None,
            states: Vec::new(),
            parent_index: None,
            actions: Vec::new(),
            bounds: None,
        }
    }

    fn unique(result: AtspiMatch) -> (AtspiNode, f32) {
        match result {
            AtspiMatch::Unique { node, score } => (node, score),
            other => panic!("expected a unique match, got {other:?}"),
        }
    }

    #[test]
    fn parses_minimal_and_compact_payloads() {
        let minimal = json!({
            "snapshot_id": "top-level-snapshot",
            "window": { "title": "Minimal window" },
            "accessibility_tree": {
                "snapshot_id": "nested-snapshot",
                "nodes": [{
                    "index": 12,
                    "role": "push button",
                    "name": "Submit",
                    "text": null,
                    "states": ["focused"],
                    "value": null
                }]
            }
        });
        let (snapshot, title, nodes) = parse_nodes_from_app_state(&minimal);
        assert_eq!(snapshot.as_deref(), Some("top-level-snapshot"));
        assert_eq!(title.as_deref(), Some("Minimal window"));
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].name.as_deref(), Some("Submit"));
        assert_eq!(nodes[0].text, None);

        let compact = json!({
            "accessibility_tree": {
                "snapshot_id": "compact-snapshot",
                "nodes": [{
                    "index": 4,
                    "role": "static",
                    "text": { "content": "hello", "character_count": 5 },
                    "parent_index": 2,
                    "actions": ["click"],
                    "bounds": { "x": 1, "y": 2, "width": 30, "height": 40 }
                }]
            },
            "focused_window": { "title": "Compact window" }
        });
        let (snapshot, title, nodes) = parse_nodes_from_app_state(&compact);
        assert_eq!(snapshot.as_deref(), Some("compact-snapshot"));
        assert_eq!(title.as_deref(), Some("Compact window"));
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].text.as_deref(), Some("hello"));
        assert_eq!(nodes[0].parent_index, Some(2));
        assert_eq!(nodes[0].bounds.as_ref().map(|b| b.width), Some(30));

        let top_level = json!({
            "title": "Top-level window",
            "nodes": [{ "index": 1, "role": "text", "text": "hello" }]
        });
        let (_, title, nodes) = parse_nodes_from_app_state(&top_level);
        assert_eq!(title.as_deref(), Some("Top-level window"));
        assert_eq!(nodes[0].text.as_deref(), Some("hello"));
    }

    #[test]
    fn exact_and_role_cue_matches() {
        let nodes = vec![
            node(1, "push button", Some("Submit")),
            node(2, "toggle button", Some("Enable Dark Mode")),
        ];
        let (matched, score) = unique(match_atspi_nodes(&nodes, "Submit", 0.55));
        assert_eq!(matched.index, 1);
        assert_eq!(score, 1.0);

        let (matched, score) = unique(match_atspi_nodes(&nodes, "Enable Dark Mode toggle", 0.55));
        assert_eq!(matched.index, 2);
        assert_eq!(score, 0.90);
    }

    #[test]
    fn hoists_static_text_to_clickable_parent() {
        let mut parent = node(10, "push button", None);
        parent.actions = vec!["click".to_owned()];
        let mut child = node(11, "static", None);
        child.text = Some("Download Invoice #2".to_owned());
        child.parent_index = Some(10);
        let nodes = vec![parent, child];

        let (matched, score) = unique(match_atspi_nodes(&nodes, "Download Invoice #2", 0.55));
        assert_eq!(matched.index, 10);
        assert_eq!(score, 0.95);
    }

    #[test]
    fn filters_hidden_and_zero_bounds_nodes() {
        let mut hidden = node(1, "button", Some("Submit"));
        hidden.states = vec!["HIDDEN".to_owned()];
        let mut zero_bounds = node(2, "button", Some("Submit"));
        zero_bounds.bounds = Some(AtspiBounds {
            width: 0,
            ..AtspiBounds::default()
        });
        let visible = node(3, "button", Some("Submit"));
        let nodes = vec![hidden, zero_bounds, visible];

        let (matched, _) = unique(match_atspi_nodes(&nodes, "Submit", 0.55));
        assert_eq!(matched.index, 3);
    }

    #[test]
    fn reports_ambiguous_prefixes() {
        let nodes = vec![
            node(1, "button", Some("Save Draft")),
            node(2, "button", Some("Save As")),
        ];
        match match_atspi_nodes(&nodes, "Save", 0.55) {
            AtspiMatch::Ambiguous(nodes) => assert_eq!(nodes.len(), 2),
            other => panic!("expected ambiguity, got {other:?}"),
        }
    }

    #[test]
    fn reports_structured_miss_reasons() {
        assert!(matches!(
            match_atspi_nodes(&[], "Submit", 0.55),
            AtspiMatch::Miss(MissReason::EmptySubtree)
        ));

        let canvas_and_button = vec![
            node(1, "canvas", Some("Drawing")),
            node(2, "button", Some("Cancel")),
        ];
        assert!(matches!(
            match_atspi_nodes(&canvas_and_button, "does not exist", 0.55),
            AtspiMatch::Miss(MissReason::CanvasDetected)
        ));

        let unrelated = vec![node(1, "button", Some("Cancel"))];
        assert!(matches!(
            match_atspi_nodes(&unrelated, "does not exist", 0.55),
            AtspiMatch::Miss(MissReason::LowConfidence)
        ));
    }

    #[test]
    fn summary_filters_interactivity_deduplicates_and_truncates() {
        let mut nodes: Vec<AtspiNode> = (0..60)
            .map(|index| {
                let name = format!("Item {index}");
                node(index, "button", Some(&name))
            })
            .collect();
        nodes.push(node(60, "static", Some("Item 0")));
        nodes.push(node(61, "static", Some("Item 0")));

        let all = format_screen_summary(&nodes, false, None, 10_000);
        assert!(all.contains("[static] Item 0"));
        assert_eq!(all.matches("[static] Item 0").count(), 1);

        let interactive = format_screen_summary(&nodes, true, None, 10_000);
        assert!(!interactive.contains("[static]"));

        let filtered = format_screen_summary(&nodes, false, Some("iTeM 59"), 1_000);
        assert_eq!(filtered, "[button] Item 59");

        let truncated = format_screen_summary(&nodes, false, None, 400);
        assert!(truncated.chars().count() <= 400);
    }

    #[test]
    fn interactive_content_matching_prefers_specific_buttons_over_labels_and_generic_chrome() {
        // GTK4 exposes a clickable button alongside a non-clickable child label with the same name.
        let modal_nodes = vec![
            node(1, "button", Some("Close Popup")),
            node(2, "label", Some("Close Popup")),
            node(3, "button", Some("Refresh")),
        ];
        let (matched, _) = unique(match_atspi_nodes(
            &modal_nodes,
            "Close button of the pop-up modal",
            0.55,
        ));
        assert_eq!(matched.index, 1);

        // Multi-word descriptive target should beat generic 1-word chrome buttons ("Close").
        let chrome_nodes = vec![
            node(10, "push button", Some("Close")),
            node(11, "push button", Some("Close")),
            node(12, "push button", Some("Dismiss breaking news")),
        ];
        let (matched, _) = unique(match_atspi_nodes(
            &chrome_nodes,
            "breaking news bar close button",
            0.55,
        ));
        assert_eq!(matched.index, 12);
    }
}
