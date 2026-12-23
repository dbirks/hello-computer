# Evals

Scenarios live in `evals/scenarios/`:

- `regression/` — the fixed suite the hill-climber sees.
- `holdout/` — written by a worker, scored only in audits. Never read while tuning.
  Run it with `bench run --hide-details` so no ids, goals or run directories are stored.

## Adding a scenario

One TOML file per task, any name, anywhere under the scenario directory:

```toml
id = "mail-send-basic"            # unique across the whole directory
app = "mail"                      # mail, music, news or shop
goal = "Email Priya that the report is ready"
max_ticks = 20                    # optional; caps the engine
confirm = "approve"               # approve or reject: how the simulated user answers risky steps
options = {}                      # passed to the mock's initialState
expect = "done"                   # or "needs_user", or "any" when the checks are the whole judge

[[interrupts]]
after_tick = 3                    # sent as a correction once that tick's action ran
text = "Actually, send that to Alex instead"

[[checks]]
pointer = "/sent/0/to"            # JSON pointer into the full state from GET /__state/<app>
op = "equals"                     # equals, contains, not_contains, length, exists, absent
value = "alex@example.com"
```

Strings compare case-insensitively; arrays compare element by element. A pointer
that does not resolve fails everything except `absent` and `not_contains`.
Check the files with `bench validate --scenarios evals/scenarios/regression`.

## Running

Inside the sandbox (`HELLO_SANDBOX=1`, mock server on 8080/8081, Chromium
debugging on 9222):

```sh
cargo run --bin bench -- run --scenarios evals/scenarios/regression --repeats 3 --out score.json
cargo run --bin bench -- compare base.json candidate.json
```

Cluster Jobs split the suite: `SHARD_INDEX`/`SHARD_COUNT` pick the units where
`n % SHARD_COUNT == SHARD_INDEX` over (repeat, scenario) pairs. Join the shard
scorecards afterwards:

```sh
cargo run --bin bench -- merge all.json shard-0.json shard-1.json
```

Merge refuses cards with different label, git sha, policy, model or decider,
and duplicate (scenario, repeat) pairs. `compare` refuses a verdict when either
side has over 10% infra errors, and prints both sides' policy and models.

`bench run` lints the prompts first, resets and re-tabbing for every repeat,
retries infrastructure failures once, and counts them separately from agent
failures. Ctrl-C keeps whatever finished.

## Solvability

`evals/solvability/solve.mjs` proves every scenario is achievable through the
real UI. Inside the sandbox it opens each app in Chromium, drives it only with
CDP mouse, keyboard and wheel events aimed at visible `data-label` elements
(text goes through `Input.insertText`, the input-pipeline method for composed
text), then runs `bench oracle <id> --scenarios <dir>` to check the resulting
state. It never calls page functions, sets values from script, or posts to the
state endpoint. One tick is counted per click, hover, key, typed field or
wheel burst; waits are free.

```sh
node evals/solvability/solve.mjs                       # everything
node evals/solvability/solve.mjs --only mail-read-q4-report
node evals/solvability/solve.mjs --reveal-holdout      # audits only
```

Each scenario `id` has one solution file, `evals/solvability/<suite>/<id>.mjs`,
exporting `{ steps: [...] }` with `click`, `hover`, `type: [label, text]`,
`key`, `wait` and `waitForLabel` steps. The driver resets the app before every
scenario. Holdout results stay aggregated (`holdout: N/12 solvable`) unless
`--reveal-holdout` is passed, so tuning runs never see holdout goals.

## Policy

`bench run --policy direct|split` picks the engine policy for one run; without
the flag, `engine.policy` in the config decides (`ENGINE_POLICY` overrides it).

- `direct`: one planner call per step.
- `split`: the planner lays out waypoints and the `[decider]` model answers the
  fast questions. `kind = "chat"` uses the planner model itself, `kind = "valen"`
  uses Valen-Decision (`DECIDER_KIND` overrides the kind). A split run without
  a decider is refused before any scenario runs.

Every scorecard records the policy that ran, the decider kind and model for
split runs, and the engine settings that affect results (max_ticks,
no_progress_limit, settle_ms, ledger_compact_threshold, planner effort and
temperature), so two cards can be told apart later. URLs and keys are never
recorded.
