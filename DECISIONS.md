# Decisions

Living log of step-back reviews, Gemini Neon second opinions, pre-registered experiment rules, and results for `hello-computer` v2.

- Lasting architectural choices live in [docs/adrs/](docs/adrs/README.md).
- Reverted hill-climbing dead ends live in `eval/lessons.md`.
- The complete v1 decision log (144 sections from the turn-based Mistral/Valen prototype) is archived on branch `v1-archive`.

---

## Entry Template

```markdown
## N. Short title (YYYY-MM-DD, HH:MM)

**Hypothesis & Rule (written before run):** ...

**Result (N runs, model, build sha):** ...

**Decision:** kept | not kept | dropped — and why.

**Second opinion (if applicable):**
| Advice | Decision | Why |
|---|---|---|
```

---

## 1. Clean break to v2 (2026-12-30)

**Decision:** Archived the v1 turn-based pixel-only prototype to branch `v1-archive` (without a git tag) and started `main` as a fresh orphan branch for the MiniCPM-o 5.5 (`fc_duplex`) + `computer-use-linux` MCP architecture. See [ADR 0001](docs/adrs/0001-duplex-companion-over-computer-use-linux.md) and [docs/SPEC.md](docs/SPEC.md).

**Carried over from `v1-archive`:**
- ADR, decision-log, and fair-eval discipline (`AGENTS.md`, `docs/adrs/`, `DECISIONS.md`, `docs/GOAL.md`)
- Rust toolchain & lint configs (`rust-toolchain.toml`, `clippy.toml`, `deny.toml`, `scripts/ci-tools.sh`, `.github/dependabot.yml`)
- Distilled safety gate rules & test vectors (`docs/safety-rules.md`)
- Deterministic zero-dependency mock web apps (`mocks/`) and 16 kHz voice test fixtures (`eval/audio_fixtures/`, `scripts/make-voice-fixtures.py`)
