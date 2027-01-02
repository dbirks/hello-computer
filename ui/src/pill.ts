import "./styles/tokens.css";
import {
  confirmDecision,
  getRuntimeFlags,
  onHelloEvent,
  resizePill,
  resumeTask,
  setMode,
  startTask,
  stopTask,
  toggleDebugWindow,
  toggleVoiceLive,
} from "./ipc";
import { isSentinelMode, type SkyCuaMode } from "./types";

const $ = <T extends HTMLElement>(id: string): T => {
  const el = document.getElementById(id);
  if (!el) throw new Error(`missing element #${id}`);
  return el as T;
};

const shell = $("pill");
const dot = $("brain-dot");
const label = $("brain-label");
const rttBadge = $("rtt-badge");
const subtitle = $("subtitle");
const voiceBtn = $<HTMLButtonElement>("btn-voice");
const stopBtn = $<HTMLButtonElement>("btn-stop");
const goalInput = $<HTMLInputElement>("goal-input");
const confirmBanner = $("confirm-banner");
const pausedBanner = $("paused-banner");

let mode: SkyCuaMode = "skycua_dual";
let voiceListening = false;
let voiceSpeaking = false;
let expanded = false;
let running = false;

function setExpanded(next: boolean): void {
  if (next === expanded) return;
  expanded = next;
  shell.classList.toggle("expanded", expanded);
  void resizePill(expanded);
}

function showSubtitle(text: string): void {
  subtitle.textContent = text;
  setExpanded(true);
}

function setBrain(state: string, text: string): void {
  dot.className = `dot ${state}`;
  label.textContent = text;
}

function setModeButtons(): void {
  for (const el of document.querySelectorAll<HTMLButtonElement>("[data-mode]")) {
    el.classList.toggle("active", el.dataset.mode === mode);
  }
}

function applyMode(next: SkyCuaMode): void {
  mode = next;
  setModeButtons();
  void setMode(next);
}

for (const el of document.querySelectorAll<HTMLButtonElement>("[data-mode]")) {
  el.addEventListener("click", () => {
    const m = el.dataset.mode as SkyCuaMode | undefined;
    if (m) applyMode(m);
  });
}

voiceBtn.addEventListener("click", () => {
  voiceListening = !voiceListening;
  voiceSpeaking = false;
  syncVoice();
  void toggleVoiceLive(voiceListening);
});

function syncVoice(): void {
  voiceBtn.classList.toggle("listening", voiceListening && !voiceSpeaking);
  voiceBtn.classList.toggle("speaking", voiceSpeaking);
  voiceBtn.setAttribute(
    "aria-label",
    voiceSpeaking ? "Assistant speaking" : voiceListening ? "Voice listening" : "Toggle voice",
  );
}

stopBtn.addEventListener("click", () => {
  running = false;
  stopBtn.classList.remove("stop-active");
  setBrain("muted", "Ready");
  confirmBanner.classList.remove("show");
  pausedBanner.classList.remove("show");
  setExpanded(false);
  void stopTask();
});

$("btn-debug").addEventListener("click", () => void toggleDebugWindow());

$("brain-status").addEventListener("click", () => {
  shell.classList.add("goal-open");
  setExpanded(true);
  goalInput.focus();
});

goalInput.addEventListener("keydown", (e) => {
  if (e.key === "Enter") {
    const goal = goalInput.value.trim();
    if (goal) {
      running = true;
      stopBtn.classList.add("stop-active");
      void startTask(goal, mode);
    }
    goalInput.value = "";
    shell.classList.remove("goal-open");
    setExpanded(false);
  } else if (e.key === "Escape") {
    shell.classList.remove("goal-open");
    setExpanded(false);
  }
});

$("btn-confirm").addEventListener("click", () => {
  confirmBanner.classList.remove("show");
  setExpanded(false);
  void confirmDecision(true);
});
$("btn-deny").addEventListener("click", () => {
  confirmBanner.classList.remove("show");
  setExpanded(false);
  void confirmDecision(false);
});
$("btn-resume").addEventListener("click", () => {
  pausedBanner.classList.remove("show");
  void resumeTask();
});
$("btn-dismiss").addEventListener("click", () => pausedBanner.classList.remove("show"));

onHelloEvent((ev) => {
  switch (ev.type) {
    case "episode_state_changed": {
      if (ev.mode) applyModeSilent(ev.mode);
      running = ev.state !== "idle" && ev.state !== "completed" && ev.state !== "error";
      stopBtn.classList.toggle("stop-active", running);
      if (ev.state === "idle" || ev.state === "completed") {
        setBrain("muted", ev.state === "completed" ? "Done" : "Ready");
        rttBadge.style.display = "none";
        shell.classList.remove("slow");
        setExpanded(false);
      } else if (ev.state === "fast_acting") {
        setBrain("fast", "Acting");
        shell.classList.remove("slow");
      } else if (ev.state === "slow_thinking") {
        setBrain("slow", "Thinking…");
        shell.classList.add("slow");
        if (ev.detail) showSubtitle(ev.detail);
      } else if (ev.state === "confirm_required") {
        setBrain("slow", "Confirm?");
        shell.classList.add("slow");
      } else if (ev.state === "paused_takeover") {
        setBrain("takeover", "Paused — you took control");
        pausedBanner.classList.add("show");
        setExpanded(true);
      } else if (ev.state === "error") {
        setBrain("takeover", ev.detail ?? "Error");
      }
      break;
    }
    case "step_telemetry": {
      const slow = ev.route === "native" || ev.rtt_ms > 1000;
      rttBadge.textContent = `${ev.rtt_ms}ms`;
      rttBadge.style.display = "inline";
      rttBadge.style.color = slow ? "var(--slow)" : "var(--fast)";
      if (slow) {
        setBrain("slow", "Thinking…");
        shell.classList.add("slow");
        if (ev.short_plan) showSubtitle(`Plan: ${ev.short_plan}`);
      } else {
        setBrain("fast", "Acting");
        shell.classList.remove("slow");
      }
      break;
    }
    case "overlay_action":
      shell.classList.toggle("watch-only", ev.watch_only);
      break;
    case "takeover_detected":
      setBrain("takeover", "Paused — you took control");
      pausedBanner.classList.add("show");
      setExpanded(true);
      break;
    case "safety_confirm_requested":
      $("confirm-reason").textContent = `${ev.reason} — ${ev.action_summary}`;
      confirmBanner.classList.add("show");
      setExpanded(true);
      break;
    case "voice_event":
      if (ev.kind === "listening") { voiceListening = true; voiceSpeaking = false; syncVoice(); }
      if (ev.kind === "speaking") { voiceSpeaking = true; syncVoice(); }
      if (ev.kind === "transcript" && ev.text) showSubtitle(ev.text);
      if (ev.kind === "barge_in") { voiceSpeaking = false; syncVoice(); }
      break;
  }
});

function applyModeSilent(next: SkyCuaMode): void {
  mode = next;
  setModeButtons();
}

if (isSentinelMode()) document.body.classList.add("sentinel-mode");

void getRuntimeFlags().then((flags) => {
  if (flags.sentinel) document.body.classList.add("sentinel-mode");
  if (flags.mode) applyModeSilent(flags.mode);
  shell.classList.toggle("watch-only", flags.watch_only);
  voiceListening = flags.voice_live;
  syncVoice();
});