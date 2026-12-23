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

Merge refuses cards with different label, git sha, policy or model, and
duplicate (scenario, repeat) pairs. `compare` refuses a verdict when either
side has over 10% infra errors.

`bench run` lints the prompts first, resets and re-tabbing for every repeat,
retries infrastructure failures once, and counts them separately from agent
failures. Ctrl-C keeps whatever finished.
