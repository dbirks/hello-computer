# 5. Use only GitHub's own actions in CI

Status: accepted, 2026-12-23

## Context
Each third-party action adds a maintainer who could change what runs in our builds. The first version of CI used two, for caching and for installing tools.

## Decision
Use only actions published by GitHub, pinned to a commit hash. Install other tools from their official releases with a pinned checksum, in `scripts/ci-tools.sh`. The secret scanner runs from a container pinned by digest. Workflows get read-only permissions unless a job needs more.

## Consequences
- Fewer parties to trust, and nothing changes under us.
- Dependabot still updates the actions. Tool versions and checksums are updated by hand.
