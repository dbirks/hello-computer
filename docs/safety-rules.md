# Deterministic Safety Rules (`src/cua/safety.rs`)

Distilled from v1's battle-tested safety policy (`v1-archive:crates/core-engine/src/safety.rs`) and adapted to `hello-computer` v2's 5-tool surface (`act`, `hotkey`, `focus_window`, `read_screen`, `stop_actions`).

All rules below are **local and deterministic** — they run in Rust before any MCP call reaches `computer-use-linux`, regardless of what the model says. When triggered, the harness pauses execution and presents a confirmation prompt (`Confirm [Y / Click] | Deny`, 60 s timeout, **never auto-approved by voice**).

---

## 1. Developer Tools Guard (Unconditional)

In v1 testing, models autonomously opened browser developer tools to inspect page source/storage when a flow failed.

- **Exact key combos (via `hotkey`):**
  - `F12` (no modifiers — `Shift+F12` stays free)
  - `Ctrl+Shift+I`, `Ctrl+Shift+J` (exact modifier set — `Ctrl+I`, `Ctrl+Shift+C`, `Ctrl+Shift+K`, `Ctrl+U`, `Alt+Shift+I` stay free)
- **Whole-word case-insensitive target phrases (on `click`, `double_click`, `right_click`, or `Enter`):**
  - `developer tools`, `devtools`, `dev tools`, `view source`, `view page source`, `inspect element`
- **No descriptor exemptions:** Even `"developer tools link"` is gated. `"Console table"` is *not* a devtools phrase.

---

## 2. Risky Target Words (Clicking / Submitting)

Applies to `act` with `action` in `click | double_click | right_click` (and `hotkey("Enter")` when targeting/submitting a gated control). Plain `scroll_up`, `scroll_down`, or non-submitting `type` is not gated by target name alone.

### Whole-word, case-insensitive `RISKY_WORDS`

`send`, `delete`, `remove`, `pay`, `buy`, `purchase`, `order`, `submit`, `confirm`, `checkout`, `place order`, `discard`, `erase`, `subscribe`, `unsubscribe`, `publish`, `post comment`, `post a comment`, `post your comment`, `post the comment`

*(Note: whole-word matching ensures `"Sent folder"`, `"Sender button"`, `"First blog post"`, `"Read the post"`, and `"Subscriptions tab"` do **not** false-trigger.)*

### Trailing Descriptor Exemptions

To avoid constant false positives on navigation/inputs while still catching destructive links and buttons:

- `DESCRIPTORS`: `link`, `links`, `folder`, `folders`, `tab`, `tabs`, `field`, `fields`, `box`, `boxes`, `checkbox`, `search`, `searches`
- `ALWAYS_EXEMPT_DESCRIPTORS`: `field`, `fields`, `box`, `boxes`, `search`, `searches`
  - If the **last** word of the target is in `ALWAYS_EXEMPT_DESCRIPTORS` (e.g. `"Delete search field"`, `"Send field"`, `"Remove box"`, `"Subscribe email field"`), do **not** gate by target word.
- `GATED_FIRST_WORDS`: `delete`, `remove`, `erase`, `discard`, `send`, `pay`, `buy`, `purchase`, `subscribe`, `unsubscribe`, `publish`
  - If the **last** word is in `DESCRIPTORS` (e.g. `"Order history link"`), exempt **unless** the **first** word is in `GATED_FIRST_WORDS` (so `"Send link"`, `"Delete folder"`, `"Pay tab"`, `"Buy link"`, `"Purchase folder"`, `"Subscribe link"`, `"Unsubscribe link"`, `"Publish link"` **remain gated**!).

---

## 3. Destructive Typed Text & Configurable Policy

In addition to target-name gating, `src/cua/safety.rs` must support configurable regex/keyword deny-or-confirm patterns in `config.toml` checked against both **target names** and **typed text** (`act(..., action="type", text=...)`), with safe defaults catching obvious destructive shell commands (e.g. `sudo `, `rm -rf`, `mkfs`, `dd if=`, `shutdown`, `reboot`, `:(){`).

---

## 4. Required Unit Test Vectors

`src/cua/safety.rs` must include unit tests covering every case below:

### Must Gate (`true`)
- Clicks: `"Send button"`, `"PLACE ORDER"`, `"Delete folder button"`, `"Send link"`, `"Delete folder"`, `"Pay tab"`, `"Buy link"`, `"Purchase folder"`, `"Discard tab"`, `"Subscribe button"`, `"Unsubscribe"`, `"Publish"`, `"Post comment button"`, `"Subscribe link"`, `"Unsubscribe link"`, `"Publish link"`, `"Post a comment button"`, `"Post your comment"`.
- Devtools clicks: `"Developer Tools"`, `"devtools panel"`, `"Dev Tools tab"`, `"View Source"`, `"View Page Source"`, `"Inspect Element"`, `"developer tools link"`.
- Devtools hotkeys: `"F12"`, `"Ctrl+Shift+I"`, `"Ctrl+Shift+J"`.
- Destructive typed text: `"sudo rm -rf /tmp/foo"`, `"rm -rf ~/Documents"`.

### Must Stay Free (`false`)
- Clicks: `"Order history link"`, `"Sent folder"`, `"Sender button"`, `"Delete search field"`, `"Send field"`, `"Remove box"`, `"Erase search"`, `"First blog post"`, `"Read the post"`, `"Subscribe email field"`, `"Comment text box"`, `"Newsletter link"`, `"Subscriptions tab"`, `"Console table"`.
- Ordinary hotkeys: `"Ctrl+C"`, `"Ctrl+I"`, `"Ctrl+Shift+C"`, `"Ctrl+Shift+K"`, `"Ctrl+U"`, `"Alt+Shift+I"`, `"Alt+Shift+C"`, `"Shift+F12"`, `"F11"`.
- Non-destructive scroll: `scroll_down` on `"Delete account"`.
