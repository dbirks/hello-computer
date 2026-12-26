# Architecture

`crates/agent-types` is the contract. Read its source first; this file covers what types can't say. Only the orchestrator edits `agent-types`, the root `Cargo.toml`, `Cargo.lock` and each crate's `lib.rs` module list.

```text
voice / UI / CLI / MCP / bench
        | SessionCommand            ^ SessionEvent
        v                           |
   core-engine::Engine ---- Policy ---- ChatModel, Decider   (model-clients)
        |
        +---- DesktopBackend  (os-backend)
        +---- Recorder        (flight-recorder)
```

## Rules for all crates
- Positions are 0-1 fractions everywhere except inside a model client or `os-backend`.
- Libraries return `thiserror` types. Binaries use `anyhow`. No `unwrap` or `expect` outside tests.
- Log with `tracing`. Never log an API key, a base URL or image data.
- `bench` and `agent` are built static against musl, so no crate they use may link a system C library.
- Tests never call a live model. Use `wiremock`, an `axum` server on port 0, or a fake that implements the trait.

## model-clients
| Module | Public items |
|---|---|
| `encode` | `jpeg_data_url(&RgbImage, quality: u8) -> Result<String, ModelError>`, `png_base64(&RgbImage) -> Result<String, ModelError>` |
| `planner` | `ChatClient::new(&PlannerConfig) -> Result<Self, ModelError>`, implements `ChatModel`. `ChatClient::list_models(&self)` is `async` |
| `chat_decider` | `ChatDecider::new(Arc<dyn ChatModel>)`, implements `Decider`. `decider_from_config(&Config, Arc<dyn ChatModel>)` picks chat, Valen or errors on `off` |
| `valen` | `ValenDecider::new(&DeciderConfig) -> Result<Self, ModelError>`, implements `Decider` |
| `probe` | `async fn probe(&Config) -> Vec<ProbeResult>` where `ProbeResult { name, ok, detail, latency }` |
| `voice` | `VoiceClient::connect(&VoiceConfig) -> Result<Self, ModelError>`, implements `VoiceSession` |

## os-backend
`x11::X11Backend::connect(display: Option<&str>) -> Result<Self, BackendError>` implements `DesktopBackend`. The Wayland backend sits behind the `wayland` feature: `wayland::WaylandBackend::connect()` takes no argument and finds the session through the portal.

## flight-recorder
`FileRecorder::create(root: &Path, goal: &str) -> Result<Self, RecorderError>` makes `root/<YYYYMMDD-HHMMSS>_<slug>/`. It implements `Recorder`. `run_dir(&self) -> &Path`. `finish(&self, passed: Option<bool>) -> RunSummary` writes `summary.json`. `annotate(&Frame, &Annotation) -> RgbImage`. `set_system_prompt_tokens` stores the count the linter checks. `write_html_report` turns a run directory into the report `agent replay` prints.

Layout: `trace.jsonl`, `summary.json`, `frames/tick_004_raw.png`, `frames/tick_004_annotated.png`. Each trace line is the event's JSON plus `"t_ms"`, milliseconds since the run began.

## core-engine
```rust
pub struct Engine { /* backend, policy, recorder, config */ }
impl Engine {
    pub fn new(backend: Arc<dyn DesktopBackend>, policy: Box<dyn Policy>,
               recorder: Arc<dyn Recorder>, config: EngineConfig) -> Self;
    /// Runs one goal to a terminal status.
    pub async fn run(&mut self, goal: &str, commands: &mut mpsc::Receiver<SessionCommand>,
                     events: &broadcast::Sender<SessionEvent>) -> SessionStatus;
}

pub struct StepContext<'a> {
    pub goal: &'a str,
    pub ledger: &'a Ledger,
    pub frame: &'a Frame,
    pub window: Option<&'a WindowInfo>,
    pub tick: u32,
    pub last: Option<&'a LastAction>,   // action, target, fraction of screen changed
    pub effort: Effort,
    pub turn_limit: Option<u32>, // shown to the model as "Turn N of M."
}
pub enum Step {
    Act { action: Action, target: String, note: Option<String>, risk: bool,
          why_risky: String },   // the model's own sentence about a risky action
    Done { message: String },
    AskUser { question: String },
}
#[async_trait]
pub trait Policy: Send {
    fn name(&self) -> &str;
    fn system_prompt(&self) -> &str;
    async fn next_step(&mut self, ctx: StepContext<'_>, recorder: &dyn Recorder) -> Result<Step, ModelError>;
    async fn summarize(&mut self, lines: &[String]) -> Result<String, ModelError>;
}
```

- **`growing` is the default policy** (`[engine] policy` in `config.example.toml`, measured in `DECISIONS.md` sections 98 to 113). `GrowingPolicy` makes one planner call per step and keeps the conversation: its own earlier answers and up to `max_images` (40) screenshots. The start of the request never changes, so the model server can reuse about 94% of it. When the pictures are used up, the conversation starts afresh from the goal and the ledger.
- `DirectPolicy` also makes one planner call per step, but sends only the goal, the ledger and the newest screenshot. It reads about seven times fewer tokens and is better when clicks get lost, and worse on long tasks and changes of mind.
- `SplitPolicy` uses a planner plus a `Decider` (`[decider] kind` must be `chat` or `valen`; the default `off` only works with `direct` and `growing`). The planner answers with a first action plus follow-up steps. The decider checks each follow-up one by one against a fresh screenshot and answers `Go`, `Alternative` or `Stop`. The planner call streams: the first action runs as soon as it is ready, while the rest of the answer is still arriving, and the follow-ups are resolved on the next step.
- **Prompt order never changes:** system prompt, then goal and ledger, then the volatile tail (turn line, window, last action), then the screenshot. Nothing before the tail may contain a time, run ID or tick number.
- The **ledger** is append-only text. It is compacted only past `ledger_compact_threshold`.
- `Correct` adds a `UserUpdate:` line to the ledger. The `Goal:` line is never rewritten. The next decision notices the new line and makes one extra planner call that restates the goal in light of the correction (`engine/goal_now.rs`). The prompt then shows the restated goal under `Goal now:` until the next correction. One `GoalRestated` trace event is recorded. A restatement that fails leaves the goal alone.
- **Four checks sit between a decision and its action,** all on by default:
  - `look_again`: one fresh picture right before a click. If the screen has moved, the click is skipped and the policy decides again.
  - `check_recipient`: a mail does not go to a bare name. With a `[decider]` configured, the engine asks it whether a contact list is open before Enter or Tab is pressed on a name (`engine/recipient_look.rs`).
  - `is_risky` in `safety.rs`: words such as "send" or "delete", and the keys that open the browser's developer tools, always need the user's yes, whatever the planner says.
  - `type_at_cursor` types without clicking first, so a selection or a cursor position is not lost.
- A risky step pauses for `Confirm`. Rejecting it adds a ledger line and the run goes on, unless the same action and target is refused again; that ends the run with `NeedsUser`.

## One turn of the engine
`Engine::run` calls `run_loop` in `crates/core-engine/src/engine.rs`. Each turn does these steps in order. The files below are under `crates/core-engine/src/engine/`.

| Step | What happens | File |
|---|---|---|
| Stop check | Fail when `max_ticks` or `max_run_secs` is used up. | `engine.rs` |
| Pause | Wait while the run is paused. | `control.rs` (`wait_until_resumed`) |
| Compact | Summarise old ledger lines past the threshold. | `compact.rs` (`maybe_compact`) |
| Look | Capture the frame and the active window. | `control.rs` (`capture_with_controls`) |
| Decide | Build the `StepContext`, call the policy, and let commands and takeovers land while the model thinks. | `decide.rs` |
| End or carry | `Done` and `AskUser` end the run; `Act` carries the action on. | `engine.rs` |
| Confirm | Ask about a risky action and re-capture the screen after approval. | `confirm.rs` (`confirm_before_act`), wording in `details.rs` |
| Pause again | Wait out a pause that started during the confirmation. | `control.rs` |
| Act | Send the action to the backend. | `action.rs` (`perform_action`), `fill.rs` (`perform_fill`) |
| Record | Write the `ActionExec` line, the screen diff and the ledger line. | `record.rs` (`record_turn`), change measured in `progress.rs` |

`state.rs` holds `RunState`, `RunIo`, `StepInput` and `PolicyOutcome`. `goal_now.rs` is shared by both policies and is not part of the loop itself.

## Service and clients
`agent serve` runs the engine and listens on a Unix socket, mode 0600: `$HELLO_COMPUTER_SOCKET` when it is set, otherwise `$XDG_RUNTIME_DIR/hello-computer.sock`. A stale socket file is removed. Clients send one `ClientMessage` per line as JSON and receive one `ServerMessage` per line. On connecting, a client gets the current status, the microphone state, then this run's trace events so far. The GTK window (`hello-computer-ui`), the GNOME extension and other tools are all ordinary clients, so none of them can crash a run.

```json
{"type":"start","goal":"Open the music app"}
{"type":"status","status":{"state":"running"}}
{"type":"trace","event":{"event":"action_exec","tick":3,"action":{"action":"click","at":{"x":0.42,"y":0.18},"button":"left","count":1},"target":"Compose button","took_ms":52}}
```

## Mock sites
`mocks/server.mjs` is Node with no dependencies. The app port (default 8080) serves the sites. The control port (default 8081) is for tests only, and the agent is never told about it.

| Request | Result |
|---|---|
| `GET :8080/<app>/` | the page |
| `GET :8080/<app>/api/state` | `view(state)` as JSON |
| `POST :8080/<app>/api/action` | runs `reduce(state, action)`, returns the new view |
| `GET :8081/__health` | readiness, used by `sandbox.sh` and `bench` |
| `GET :8081/__state/<app>` | full state |
| `POST :8081/__reset` with `{"app": "mail", "options": {}}` | back to `initialState(options)` |

Each `mocks/<app>/app.mjs` exports `initialState(options)`, `reduce(state, action)` and `view(state)`. They are pure and have no clock or randomness, so a run can be repeated exactly. `state.log` is an array of every action applied. Every interactive element has a `data-label` with a short human description, such as `Compose button`. Labels are not guaranteed unique on one page: the music sidebar entry and the large home tile carry the same `Open playlist <name>`. The grounding test reads them.

## Scenarios
```toml
id = "mail-send-basic"
app = "mail"
goal = "Email Priya that the report is ready"
max_ticks = 20
confirm = "approve"          # or "reject": how the simulated user answers risky steps
options = {}                 # passed to initialState
expect = "done"              # or "needs_user", or "any" when both endings are reasonable

[[interrupts]]
after_tick = 3               # once this many actions have finished
text = "Actually, send that to Alex instead"

[[checks]]
pointer = "/sent/0/to"       # JSON pointer into the full state
op = "equals"                # equals, contains, not_contains, length, exists, absent
value = "alex@example.com"
```

## Sandbox
One container runs Xvfb, Openbox, Chromium with its debugging port on 9222, the mock server, x11vnc and noVNC on 6080. It sets `HELLO_SANDBOX=1`. `bench` refuses to run without that, so it can never drive a real desktop. A separate headless GNOME container under `sandbox/gnome/` runs the Wayland backend and the shell extension.