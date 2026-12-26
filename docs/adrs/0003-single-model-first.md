# 3. Start with one model choosing every action

Status: accepted, 2026-12-23. Revisited on 2026-12-26: see record 7.

## Context
The spec splits work between a planner and a fast decision model, Valen. Valen isn't deployed, and no GUI-grounding score has been published for it. Using the planner in both roles would pay for two slow calls and tune prompts for the wrong model.

## Decision
The engine asks a `Policy` for the next step. `DirectPolicy` makes one planner call that returns the action and its target. `SplitPolicy`, the spec's design, uses a planner and a `Decider`. Both share the same loop, safety checks and recorder.

## Consequences
- There is a working baseline now, and a fair comparison later.
- The split design has to beat the baseline on accuracy and total task time to become the default.
