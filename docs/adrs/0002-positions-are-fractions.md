# 2. Screen positions are fractions from 0 to 1

Status: accepted, 2026-12-23

## Context
Valen answers in 0-1, Mistral is most reliable in 0-1000, and desktops use pixels, sometimes scaled for HiDPI. Mixing them is a classic source of missed clicks.

## Decision
Everything between crates uses 0-1 with the origin at the top left. Model clients convert on the way in. `os-backend` converts to pixels on the way out.

## Consequences
The engine never needs to know the resolution or scale factor, which also keeps X11 assumptions out of it.
