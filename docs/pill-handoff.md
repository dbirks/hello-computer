# Pill UI handoff: one pill for Windows, Mac and Linux

Status: design chosen 2027-01-01, nothing built yet. Written against `main` at `6e1bb58`, from reading the code, not running it.

![Every state of the pill](images/pill-states.png)

![Where the pill sits on Mac, Windows and Linux](images/pill-placement.png)

## Decided

- At rest it is a little black pill: a ring, "Ask" and a mic button. It can always be clicked.
- The app is moving off `computer-use-linux` to something cross-platform, with SkyCUA choosing the actions.
- Voice stays off until the user clicks it.

## Leading option, confirm with a trial

- **Toolkit:** Tauri 2. See "Order of work", step 1.
- **Place:** bottom middle on every system.

## Before changing code

This reverses parts of accepted ADRs. Add new numbered ones; do not edit the old ones away.

- 0001: `computer-use-linux` as the hands, and MiniCPM-o choosing the actions
- 0003: Linux-only screen capture and kill switch
- 0004: one crate with a GTK4 pill

`AGENTS.md` and `docs/SPEC.md` still describe the Linux-only app. Update them along with the ADRs.

## What SkyCUA changes

SkyCUA paper: https://arxiv.org/abs/2612.48821. Code: https://github.com/Accio-org/SkyCUA.

| SkyCUA | So the pill |
| --- | --- |
| Takes a goal as text, plus screenshots and history | Accepts typing as well as talking |
| Quick path gives an operation and a point, with no reasoning text | Shows the user's goal, not a button name. A yellow circle shows where. |
| Can act several times a second | Never shows step-by-step text. Moving the mouse pauses it. |
| Paper describes no safety check and no "ask the user" action | Asking first stays our job |
| Repo has no desktop client | Our app takes the screenshots and does the clicking |

Hardware: the vLLM quick start needs Linux x86-64 and a CUDA build setup, so Windows and Mac apps must reach a model server over the network. The repo page links 27B weights only; the paper also reports a 9B. Estimate: 27B at 16-bit is about 54 GB for weights alone, so a 32 GB card would need a smaller version. Whether SkyCUA runs quantised is unchecked.

Accuracy: in the paper it beats its own base model on six of eight multi-step comparisons, but it is worse on web games and on finding a single target on one screen. Test on the existing eval tasks before committing.

## Safety needs a new design

Today's gate matches words like "delete" in a button's name. A bare point has no name, so that gate would see nothing.

Before every click:

1. Reject any point inside the pill.
2. Look up the name at that point: UI Automation on Windows, Accessibility on Mac, AT-SPI on Linux. Run the existing word rules on it.
3. If there is no name, have a model read a crop around the point.
4. If it is risky, or still unknown in a risky place, ask. Show the crop.
5. Just before clicking, check the spot still looks the same.

Enter and other submitting keys need the same check on whatever has focus. Keep the typed-text rules.

## The states

Yellow means it has the mouse. Bars mean the mic is on.

| State | Shows |
| --- | --- |
| At rest | Ring, "Ask", mic button. Nothing heard or seen. |
| Typing | Text box, mic button. Escape closes. |
| Listening | Bars, "Listening", Mic off |
| Working | Yellow dot, or yellow bars if the mic is on; the goal; Stop |
| You took the mouse | "Paused. You have the mouse." Stop, Carry on |
| Asking first | "Click this?", picture of the spot, Don't click, Click it, seconds left |
| Done | One short reply, then back |
| Connection lost | Broken ring, "Can't reach the model. Trying again.", Stop |

Rules:

- Only a real click or key answers a question. Voice and injected input never do. No answer means no.
- Real mouse movement pauses; the app's own movement must not. Spike this per system.
- It never takes the mouse back by itself.
- A global shortcut also stops it.
- Screen pictures are sent only while working or listening.

Look: black `#000`, 1 px edge `rgba(255,255,255,.2)`, text `#f4f4f5`, quiet text `#b4b6bb`, button `#2c2d31`, yellow `#f5b800`. Each system's own font, 15 on 22 px. Height 48, radius 24. Widths 128 at rest, 240 to 470 open. Grows upward from the bottom middle, 12 px above the Dock or taskbar. Draggable, and remembers where it was put.

## The pill window on each system

| | Stay on top, don't take focus | Keep the pill out of screenshots |
| --- | --- | --- |
| Windows | Topmost, non-activating window | `WDA_EXCLUDEFROMCAPTURE` |
| Mac | Non-activating `NSPanel` (Tauri: `tauri-nspanel`) | Exclude our own window in the ScreenCaptureKit filter. `sharingType = .none` is reported not to work on macOS 15 and later. |
| GNOME | No Wayland way to do it. Run the pill through XWayland. | No standard way; paint over the pill's area in the picture |
| Sway, Hyprland, KDE | Layer shell, or XWayland | Same as GNOME |

Typing needs keyboard focus, so take it only while the text box is open and hand it back before acting.

On every system, also paint over the pill's area and reject clicks there. That covers any case the system calls miss.

GNOME extension: not now. XWayland should give top placement without a second codebase. Try it on a real GNOME desktop first, including blur at fractional scaling. Revisit only if that fails.

## Shape of the app

- **Rust core:** session, goal, safety, pause and stop. Keep `safety.rs`, `trace.rs`, config and the evals.
- **Policy:** a trait with SkyCUA as the first one: goal, pictures and history in; one action out.
- **Hands and eyes:** a trait for screenshot, click, type, scroll and name-at-point. Look at Cua Driver (MIT, speaks MCP, covers all three systems) before writing our own.
- **Voice:** MiniCPM-o can stay as the ear that turns speech into a goal.
- **Pill:** one UI for all three systems. It only draws state and sends clicks.

Tauri 2 keeps the core in Rust and makes the pill identical everywhere. Known risk: transparent windows on Mac have had open bugs.

## Order of work

1. Trial: an empty pill on Windows, Mac and GNOME. On top, clickable, takes no focus, missing from screenshots.
2. Trial: SkyCUA against the existing eval tasks, including the delete one.
3. Name-at-point and the new safety check.
4. Pause on real mouse movement.
5. The full pill, with a demo mode that steps through every state.

All trials that move a mouse or press keys follow the rule in `AGENTS.md`: Docker sandbox only, never the host desktop. Windows and Mac need their own sandboxes, such as virtual machines; this is not set up yet.

## Bugs in the GTK pill not to carry over

- Replies never clear. `client.rs` only appends, and `TextDone` is ignored.
- A lost connection keeps the last status, such as "Listening...". Nothing sets `PillStatus::Error`.
- "Idle" still sends mic audio and a screen picture every second. Mute stops only the audio.
- Stop during a question leaves it on screen with buttons that do nothing.
- After a yes, the status goes to Idle while the click happens.
