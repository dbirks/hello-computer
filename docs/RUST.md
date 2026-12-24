# Rust in this repo

A short guide if Rust is new to you: how the project is laid out, what to type, and why it is set up this way.

## Words you'll meet
- **Crate**: a package of Rust code. This repo has several, under `crates/`.
- **Workspace**: a group of crates built together, sharing one lockfile and one `target/` folder.
- **Cargo**: the build tool and package manager. **rustup** installs Rust itself.
- **Clippy**: the linter. **rustfmt**: the formatter.

## Everyday commands
| Command | What it does |
|---|---|
| `just` | lists every shortcut |
| `just check` | everything CI checks; run it before you commit |
| `just c core-engine` | quick check of one crate |
| `just fmt` | formats the code |
| `cargo test -p core-engine` | tests one crate |
| `cargo doc --open` | builds and opens the docs for this code and its dependencies |

You need `rustup` and `just`. `scripts/ci-tools.sh` installs both `just` and `cargo-deny` from their official releases, each checked against a pinned checksum. The UI also needs the GTK 4 development files, and the `wayland` feature below needs the PipeWire development files.

## Which Rust version
`rust-toolchain.toml` pins an exact version. rustup reads it and installs that version the first time you run `cargo` here, so your machine and CI always match.

**To update:** change `channel` in `rust-toolchain.toml`, run `just check`, fix any new lints, and commit that alone. `rust-version` in `Cargo.toml` is the oldest Rust we claim to support. Keep it in step.

## Dependencies
- Versions are listed once, in `[workspace.dependencies]` in the root `Cargo.toml`. A crate uses one with `serde.workspace = true`, so two crates can't drift apart.
- `"1.0.230"` means "1.0.230 or any later 1.x", not exactly that version. Cargo treats 1.x releases as compatible.
- `Cargo.lock` records the exact version of everything. It is committed, so every build uses the same code. `--locked` makes a build fail instead of quietly changing it.

| To | Run |
|---|---|
| add one | add it to `[workspace.dependencies]`, then `name.workspace = true` in the crate |
| update within the allowed ranges | `cargo update` |
| see why something is there | `cargo tree -i NAME` |
| check for security problems and licences | `just deny` |

Dependabot opens one grouped pull request a week per ecosystem, so at most two: one for Cargo dependencies, one for GitHub Actions. If CI passes, it is usually safe to merge.

## House rules, and why
- **No `unwrap()` outside tests.** It crashes the program when something is missing. Return an error with `?`.
- **No `unsafe`.** The compiler can't check that code for memory mistakes. Exceptions need a comment explaining why.
- **Library crates have their own error types** (`thiserror`), so callers can react to each kind. **Programs use `anyhow`**, which is simpler when the only thing left to do is show the message.
- **Warnings fail CI.** Clippy's advice is also a good way to learn the language.

## Two builds
The normal build uses your system's libraries. `just sandbox-bins` builds fully static programs (the `musl` target) that run inside any container. See [ADR 4](adrs/0004-static-binaries-for-the-sandbox.md).

## Cargo features
A feature is a named switch in a crate's `Cargo.toml` that adds dependencies and code to the build only when it is turned on with `--features`. The default build leaves them off, so most machines never compile code they cannot use. This repo's example: `os-backend` has a `wayland` feature (the portal, PipeWire and libei code for GNOME Wayland) that is off by default, and `just agent-wayland` builds the agent with `mcp-cli/wayland`, which turns it on.

## Learning more
[The Rust Book](https://doc.rust-lang.org/book/) is the standard start. In this repo, begin with `crates/agent-types`: it is small, and everything else builds on it.
