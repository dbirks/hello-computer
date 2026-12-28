// Learned tools: the planner calls a saved stretch of steps by name.
// Poisoned locks are test failures; concise unwraps make fake assertions readable.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::{collections::BTreeMap, sync::Arc};

use agent_types::{Action, TraceEvent};
use common::*;
use core_engine::{
    GrowingPolicy, Ledger, Policy, ReplayPolicy, Step,
    replay::{RecipeAction, RecipeStep, StepPicture, Tool, ToolLibrary, ToolValue},
};
use replay_support::*;
use serde_json::{Value, json};

/// A click step with the given target.
fn click(target: &str) -> RecipeStep {
    RecipeStep::new(RecipeAction::new("click"), target, false)
}

fn song_value() -> ToolValue {
    ToolValue {
        name: "song".into(),
        example: "Bohemian Rhapsody".into(),
    }
}

fn tool_with(name: &str, values: Vec<ToolValue>, steps: Vec<RecipeStep>) -> Tool {
    Tool {
        name: name.into(),
        what: "does a stretch of steps".into(),
        values,
        steps,
    }
}

fn library_with(tools: Vec<Tool>) -> ToolLibrary {
    ToolLibrary { tools }
}

/// The library the end-to-end tests use: two tools, two steps each.
fn library() -> Arc<ToolLibrary> {
    Arc::new(library_with(vec![
        tool_with(
            "search_song",
            vec![song_value()],
            vec![
                RecipeStep::new(
                    RecipeAction {
                        text: "{song}".into(),
                        ..RecipeAction::new("fill")
                    },
                    "Search songs field",
                    false,
                ),
                click("Row {song}"),
            ],
        ),
        tool_with(
            "add_to_playlist",
            vec![ToolValue {
                name: "playlist".into(),
                example: "Road trips".into(),
            }],
            vec![click("More options button"), click("Add to {playlist}")],
        ),
    ]))
}

/// The replay policy of the end-to-end tests: the growing policy with the
/// library around a replay policy with the same library, and no recipe.
fn replay_with(
    planner: Arc<FakeChatModel>,
    decider: Arc<ScriptedDecider>,
    lib: Arc<ToolLibrary>,
) -> ReplayPolicy {
    let inner = GrowingPolicy::new(planner.clone(), 8).with_tools(Some(Arc::clone(&lib)));
    ReplayPolicy::new(planner, decider, None, Box::new(inner)).with_tools(Some(lib))
}

/// A `use_tool` answer with the given tool name and value lines.
fn use_tool_json(name: &str, text: &str) -> Value {
    json!({
        "seen": "the screen is ready", "action": "use_tool", "target": name,
        "x": 0, "y": 0, "text": text, "replace": false, "submit": false,
        "amount": 0, "why_risky": "", "risky": false, "progress": ""
    })
}

fn has_escalation(recorder: &FakeRecorder, reason: &str) -> bool {
    recorder
        .events()
        .iter()
        .any(|event| matches!(event, TraceEvent::Escalation { reason: held, .. } if held == reason))
}

#[test]
fn fill_puts_values_into_target_and_text() {
    let lib = library();
    let tool = lib.tool("search_song").unwrap();
    let mut values = BTreeMap::new();
    values.insert("song".to_owned(), "Bohemian Rhapsody".to_owned());
    let steps = tool.fill(&values).unwrap();
    assert_eq!(steps[0].action.text, "Bohemian Rhapsody");
    assert_eq!(steps[0].target, "Search songs field");
    assert_eq!(steps[1].target, "Row Bohemian Rhapsody");
}

#[test]
fn fill_refuses_missing_unknown_empty_and_too_long_values() {
    let lib = library();
    let tool = lib.tool("search_song").unwrap();
    let mut values = BTreeMap::new();
    // A missing value.
    assert!(tool.fill(&values).is_err());
    values.insert("song".to_owned(), "Bohemian Rhapsody".to_owned());
    // An unknown value.
    values.insert("other".to_owned(), "x".to_owned());
    assert!(tool.fill(&values).is_err());
    values.remove("other");
    // An empty value.
    values.insert("song".to_owned(), String::new());
    assert!(tool.fill(&values).is_err());
    // A value longer than 200 characters.
    values.insert("song".to_owned(), "a".repeat(201));
    assert!(tool.fill(&values).is_err());
    // Exactly 200 characters fit.
    values.insert("song".to_owned(), "a".repeat(200));
    assert!(tool.fill(&values).is_ok());
}

#[test]
fn validate_refuses_a_risky_step() {
    // The step marked risky by the planner of the saved run.
    let marked = RecipeStep::new(RecipeAction::new("click"), "Row {song}", true);
    let lib = library_with(vec![tool_with(
        "t",
        vec![song_value()],
        vec![click("Row {song}"), marked],
    )]);
    assert!(lib.validate().is_err());
    // A step the safety rules call risky on their own: a two-line text
    // outside a text area.
    let typed = RecipeStep::new(
        RecipeAction {
            text: "a\nb".into(),
            ..RecipeAction::new("fill")
        },
        "Terminal window",
        false,
    );
    let lib = library_with(vec![tool_with(
        "t",
        vec![song_value()],
        vec![click("Row {song}"), typed],
    )]);
    assert!(lib.validate().is_err());
}

#[test]
fn validate_refuses_too_few_and_too_many_steps() {
    let one = library_with(vec![tool_with("t", vec![], vec![click("only")])]);
    assert!(one.validate().is_err());
    let many: Vec<RecipeStep> = (0..13).map(|i| click(&format!("Row {i}"))).collect();
    let lib = library_with(vec![tool_with("t", vec![], many)]);
    assert!(lib.validate().is_err());
    // Twelve steps fit.
    let twelve: Vec<RecipeStep> = (0..12).map(|i| click(&format!("Row {i}"))).collect();
    let lib = library_with(vec![tool_with("t", vec![], twelve)]);
    assert!(lib.validate().is_ok());
}

#[test]
fn validate_refuses_a_name_that_is_not_a_plain_word() {
    // A tool name with an upper-case letter or a dash.
    let upper = library_with(vec![tool_with(
        "Search Song",
        vec![],
        vec![click("a"), click("b")],
    )]);
    assert!(upper.validate().is_err());
    let dashed = library_with(vec![tool_with(
        "search-song",
        vec![],
        vec![click("a"), click("b")],
    )]);
    assert!(dashed.validate().is_err());
    // A value name too: the placeholder syntax carries plain words only.
    let odd = ToolValue {
        name: "My Song".into(),
        example: "x".into(),
    };
    let lib = library_with(vec![tool_with(
        "t",
        vec![odd],
        vec![click("{My Song}"), click("b")],
    )]);
    assert!(lib.validate().is_err());
}

#[test]
fn validate_refuses_two_tools_with_one_name() {
    let lib = library_with(vec![
        tool_with("t", vec![], vec![click("a"), click("b")]),
        tool_with("t", vec![], vec![click("c"), click("d")]),
    ]);
    assert!(lib.validate().is_err());
}

#[test]
fn validate_refuses_placeholders_that_do_not_match_the_values() {
    // A placeholder without a value.
    let lib = library_with(vec![tool_with(
        "t",
        vec![],
        vec![click("Row {song}"), click("b")],
    )]);
    assert!(lib.validate().is_err());
    // A value without a placeholder.
    let lib = library_with(vec![tool_with(
        "t",
        vec![song_value()],
        vec![click("a"), click("b")],
    )]);
    assert!(lib.validate().is_err());
}

#[test]
fn validate_refuses_a_placeholder_target_that_carries_a_picture() {
    // The target changes with the values, so a picture cut for the saved
    // target cannot find it again.
    let picture = StepPicture {
        width: 1,
        height: 1,
        click_x: 0,
        click_y: 0,
        rows: vec!["ff".into()],
        screen_width: 16,
        screen_height: 16,
    };
    let step = click("Row {song}").with_picture(Some(picture));
    let lib = library_with(vec![tool_with(
        "t",
        vec![song_value()],
        vec![step, click("b")],
    )]);
    assert!(lib.validate().is_err());
}

#[test]
fn a_field_keeps_its_picture_when_only_the_text_changes() {
    let picture = StepPicture {
        width: 1,
        height: 1,
        click_x: 0,
        click_y: 0,
        rows: vec!["ff".into()],
        screen_width: 16,
        screen_height: 16,
    };
    let fill = RecipeAction {
        text: "{song}".into(),
        ..RecipeAction::new("fill")
    };
    let step = RecipeStep::new(fill, "Search songs", false).with_picture(Some(picture));
    let lib = library_with(vec![tool_with(
        "t",
        vec![song_value()],
        vec![step, click("b")],
    )]);
    assert_eq!(lib.validate(), Ok(()));
}

#[test]
fn a_tool_can_never_send_the_planner_in_circles() {
    // Typing at the cursor goes straight back to the planner.
    let typing = RecipeAction {
        text: "hello".into(),
        ..RecipeAction::new("type_at_cursor")
    };
    let first = RecipeStep::new(typing, "", false);
    let lib = library_with(vec![tool_with("t", vec![], vec![first, click("b")])]);
    assert!(lib.validate().is_err());
    // So does a button that a value turns into one that cannot be undone.
    let tool = tool_with(
        "t",
        vec![song_value()],
        vec![click("{song} button"), click("b")],
    );
    let values = |song: &str| [("song".to_owned(), song.to_owned())].into_iter().collect();
    assert!(tool.fill(&values("Night Bus")).is_ok());
    assert!(tool.fill(&values("Place order")).is_err());
}

/// The exact section a library of the two test tools builds, word for word.
const TWO_TOOL_SECTION: &str = "Saved stretches of steps, which you may call as a whole:\n\
search_song(song): does a stretch of steps\n\
add_to_playlist(playlist): does a stretch of steps\n\
Use a tool when its whole stretch is what comes next. Answer with action use_tool, \
the tool's name as target and the values as text, one per line, value=... When none \
fits exactly, act as usual.";

fn schema_actions(planner: &FakeChatModel) -> Vec<String> {
    let request = &planner.requests()[0];
    let schema = request.schema.as_ref().unwrap().1.clone();
    schema["properties"]["action"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap_or_default().to_owned())
        .collect()
}

#[tokio::test]
async fn without_a_library_the_prompt_and_schema_are_unchanged() {
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer("done", "")]));
    let mut policy = GrowingPolicy::new(planner.clone(), 8);
    // The prompt is the base instructions, byte for byte.
    assert_eq!(policy.system_prompt(), core_engine::direct::SYSTEM_PROMPT);
    let frame = frame(0);
    let ledger = Ledger::new();
    policy
        .next_step(
            context("goal", &ledger, &frame, 0, None),
            &FakeRecorder::default(),
        )
        .await
        .unwrap();
    // The schema carries the old action list, with no use_tool.
    let actions = schema_actions(&planner);
    assert_eq!(
        actions,
        vec![
            "click",
            "double_click",
            "right_click",
            "hover",
            "type",
            "key",
            "scroll_down",
            "scroll_up",
            "wait",
            "done",
            "ask_user",
        ]
    );
}

#[tokio::test]
async fn with_a_library_the_prompt_carries_the_section_and_the_schema_offers_use_tool() {
    let lib = library();
    assert_eq!(lib.prompt_section(), TWO_TOOL_SECTION);
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer("done", "")]));
    let mut policy = GrowingPolicy::new(planner.clone(), 8).with_tools(Some(Arc::clone(&lib)));
    // The section sits at the very end of the system prompt, after the base
    // instructions and one blank line.
    assert_eq!(
        policy.system_prompt(),
        format!(
            "{}\n\n{TWO_TOOL_SECTION}",
            core_engine::direct::SYSTEM_PROMPT
        )
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    policy
        .next_step(
            context("goal", &ledger, &frame, 0, None),
            &FakeRecorder::default(),
        )
        .await
        .unwrap();
    // The schema offers use_tool, and nothing else changed.
    let actions = schema_actions(&planner);
    assert!(actions.iter().any(|action| action == "use_tool"));
    assert_eq!(actions.len(), 12);
}

#[tokio::test]
async fn a_tool_call_runs_the_whole_stretch_and_then_asks_the_planner() {
    let lib = library();
    let planner = Arc::new(FakeChatModel::from_json(vec![
        use_tool_json("search_song", "song=Bohemian Rhapsody"),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(vec![pass(), pass()]);
    let mut policy = replay_with(planner.clone(), decider.clone(), Arc::clone(&lib));
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    // The call runs the first step of the stretch in the same turn; no
    // other planner call happens while the stretch runs.
    let first = policy
        .next_step(context("goal", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "Search songs field");
    let second = policy
        .next_step(
            context(
                "goal",
                &ledger,
                &frame,
                1,
                Some(&last_from_step(&first, 0.2)),
            ),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&second), "Row Bohemian Rhapsody");
    // The stretch is over: the planner makes the final decision.
    let third = policy
        .next_step(
            context(
                "goal",
                &ledger,
                &frame,
                2,
                Some(&last_from_step(&second, 0.2)),
            ),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(third, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 2);
    assert_eq!(decider.requests().len(), 2);
    assert!(has_escalation(&recorder, "tool: search_song"));
}

#[tokio::test]
async fn a_wrong_tool_name_is_refused_and_the_planner_takes_the_next_turn() {
    let lib = library();
    let planner = Arc::new(FakeChatModel::from_json(vec![
        use_tool_json("no_such_tool", ""),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(vec![]);
    let mut policy = replay_with(planner.clone(), decider.clone(), Arc::clone(&lib));
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let first = policy
        .next_step(context("goal", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    // The turn is a short wait whose target carries the reason.
    match &first {
        Step::Act { action, target, .. } => {
            assert!(matches!(action, Action::Wait { ms } if *ms == 100));
            assert!(target.contains("unknown tool no_such_tool"), "{target}");
        }
        other => panic!("expected a wait, got {other:?}"),
    }
    assert!(has_escalation(
        &recorder,
        "tool_refused: unknown tool no_such_tool"
    ));
    // The planner takes the next turn.
    let second = policy
        .next_step(
            context(
                "goal",
                &ledger,
                &frame,
                1,
                Some(&last_from_step(&first, 0.0)),
            ),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(second, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 2);
    assert_eq!(decider.requests().len(), 0);
}

#[tokio::test]
async fn a_missing_value_is_refused_and_the_planner_takes_the_next_turn() {
    let lib = library();
    let planner = Arc::new(FakeChatModel::from_json(vec![
        use_tool_json("search_song", ""),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(vec![]);
    let mut policy = replay_with(planner.clone(), decider, Arc::clone(&lib));
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let first = policy
        .next_step(context("goal", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    match &first {
        Step::Act { action, target, .. } => {
            assert!(matches!(action, Action::Wait { ms } if *ms == 100));
            assert!(
                target.contains("the value song of tool search_song is missing"),
                "{target}"
            );
        }
        other => panic!("expected a wait, got {other:?}"),
    }
    let second = policy
        .next_step(
            context(
                "goal",
                &ledger,
                &frame,
                1,
                Some(&last_from_step(&first, 0.0)),
            ),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(second, Step::Done { .. }));
}

#[tokio::test]
async fn a_second_tool_call_after_the_first_works() {
    let lib = library();
    let planner = Arc::new(FakeChatModel::from_json(vec![
        use_tool_json("search_song", "song=Bohemian Rhapsody"),
        use_tool_json("add_to_playlist", "playlist=Road trips"),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(vec![pass(), pass(), pass(), pass()]);
    let mut policy = replay_with(planner.clone(), decider.clone(), Arc::clone(&lib));
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    // The first stretch runs its two steps.
    let first = policy
        .next_step(context("goal", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    let second = policy
        .next_step(
            context(
                "goal",
                &ledger,
                &frame,
                1,
                Some(&last_from_step(&first, 0.2)),
            ),
            &recorder,
        )
        .await
        .unwrap();
    // The second call runs its first step in the same turn as the planner
    // answer that made it.
    let third = policy
        .next_step(
            context(
                "goal",
                &ledger,
                &frame,
                2,
                Some(&last_from_step(&second, 0.2)),
            ),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&third), "More options button");
    let fourth = policy
        .next_step(
            context(
                "goal",
                &ledger,
                &frame,
                3,
                Some(&last_from_step(&third, 0.2)),
            ),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&fourth), "Add to Road trips");
    let fifth = policy
        .next_step(
            context(
                "goal",
                &ledger,
                &frame,
                4,
                Some(&last_from_step(&fourth, 0.2)),
            ),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(fifth, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 3);
    assert_eq!(decider.requests().len(), 4);
    assert!(has_escalation(&recorder, "tool: search_song"));
    assert!(has_escalation(&recorder, "tool: add_to_playlist"));
}

#[tokio::test]
async fn a_correction_ends_the_stretch_like_a_recipe() {
    let lib = library();
    let planner = Arc::new(FakeChatModel::from_json(vec![
        use_tool_json("search_song", "song=Bohemian Rhapsody"),
        json!({"goal": "search for something else"}),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(vec![pass()]);
    let mut policy = replay_with(planner.clone(), decider.clone(), Arc::clone(&lib));
    let frame = frame(0);
    let recorder = FakeRecorder::default();
    let first = policy
        .next_step(context("goal", &Ledger::new(), &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "Search songs field");
    // The user changes their mind while the stretch runs: the stretch ends
    // as it ends a recipe, and the planner takes the turn.
    let mut ledger = Ledger::new();
    ledger.push("UserUpdate: actually search for something else");
    let second = policy
        .next_step(
            context(
                "goal",
                &ledger,
                &frame,
                1,
                Some(&last_from_step(&first, 0.2)),
            ),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(second, Step::Done { .. }));
    // The tool call, the goal said again, and the next step.
    assert_eq!(planner.requests().len(), 3);
    assert_eq!(decider.requests().len(), 1);
    assert!(has_escalation(&recorder, "user_correction"));
}

#[tokio::test]
async fn an_old_message_of_the_user_does_not_end_a_new_stretch() {
    // The user spoke before the planner called the tool. The planner has
    // read it, so the stretch must run to its end.
    let planner = Arc::new(FakeChatModel::from_json(vec![
        json!({"goal": "play the other song"}),
        use_tool_json("search_song", "song=Bohemian Rhapsody"),
    ]));
    let decider = ScriptedDecider::new(vec![pass(), pass()]);
    let mut policy = replay_with(planner.clone(), decider.clone(), library());
    let frame = frame(0);
    let recorder = FakeRecorder::default();
    let mut ledger = Ledger::new();
    ledger.push("UserUpdate: the other song");
    let first = policy
        .next_step(context("goal", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "Search songs field");
    let last = last_from_step(&first, 0.2);
    let second = policy
        .next_step(context("goal", &ledger, &frame, 1, Some(&last)), &recorder)
        .await
        .unwrap();
    assert!(!has_escalation(&recorder, "user_correction"));
    assert_eq!(decider.requests().len(), 2, "{second:?}");
}
