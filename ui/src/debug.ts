import "./styles/tokens.css";
import { getRuntimeFlags, onHelloEvent, setMode, setWatchOnly, toggleTts } from "./ipc";
import type { RoutingState, SkyCuaMode } from "./types";

const $ = <T extends HTMLElement>(id: string): T => {
  const el = document.getElementById(id);
  if (!el) throw new Error(`missing element #${id}`);
  return el as T;
};

const rtts: number[] = [];
const frames: Array<{ step: number; route: string; diff: number }> = [];
const watchToggle = $<HTMLInputElement>("toggle-watch-only");
const markersToggle = $<HTMLInputElement>("toggle-markers");

$("tab-telemetry").addEventListener("click", () => showTab(true));
$("tab-settings").addEventListener("click", () => showTab(false));

function showTab(telemetry: boolean): void {
  $("tab-telemetry").classList.toggle("active", telemetry);
  $("tab-settings").classList.toggle("active", !telemetry);
  $("panel-telemetry").hidden = !telemetry;
  $("panel-settings").hidden = telemetry;
}

function drawSparkline(): void {
  const svgEl = $("sparkline");
  svgEl.replaceChildren();
  if (rtts.length === 0) return;
  const w = 320, h = 56;
  const max = Math.max(...rtts, 100);
  const pts = rtts
    .slice(-32)
    .map((v, i) => `${((i / Math.max(1, Math.min(rtts.length, 32) - 1)) * w).toFixed(1)},${(h - 4 - (v / max) * (h - 8)).toFixed(1)}`)
    .join(" ");
  const poly = document.createElementNS("http://www.w3.org/2000/svg", "polyline");
  poly.setAttribute("points", pts);
  poly.setAttribute("fill", "none");
  poly.setAttribute("stroke", "#22C55E");
  poly.setAttribute("stroke-width", "2");
  svgEl.append(poly);
  $("rtt-summary").textContent = `${rtts.length} steps · last ${rtts[rtts.length - 1]}ms · avg ${Math.round(rtts.reduce((a, b) => a + b, 0) / rtts.length)}ms · max ${Math.max(...rtts)}ms`;
}

function renderRouting(r: RoutingState): void {
  $("c-same-frame").textContent = String(r.same_frame_count);
  $("c-repeat").textContent = String(r.repeat_action_count);
  $("c-stall").textContent = String(r.stall_detected);
  $("c-stall-count").textContent = String(r.stall_count);
  $("c-escalations").textContent = `${r.escalations_used}${r.max_slow_steps_per_ep ? ` / ${r.max_slow_steps_per_ep}` : ""}`;
  $("c-verify").textContent = String(r.verify_before_finish);
  $("c-stall-wrap").classList.toggle("alert", r.stall_detected);
}

function renderFilmstrip(): void {
  const strip = $("filmstrip");
  strip.replaceChildren();
  const recent = frames.slice(-9);
  for (let i = 0; i < 9; i++) {
    const f = recent[i];
    const card = document.createElement("div");
    card.className = "frame-card";
    card.innerHTML = f
      ? `<b>history_${i}</b>step ${f.step}<br>${f.route}<br>Δ ${f.diff.toFixed(4)}`
      : `<b>history_${i}</b>—`;
    strip.append(card);
  }
}

function appendVoice(kind: string, text?: string | null): void {
  const feed = $("voice-feed");
  const li = document.createElement("li");
  li.textContent = `${new Date().toLocaleTimeString()} ${kind}${text ? ` — ${text}` : ""}`;
  feed.prepend(li);
  while (feed.children.length > 40) feed.lastElementChild?.remove();
}

watchToggle.addEventListener("change", () => void setWatchOnly(watchToggle.checked));
markersToggle.checked = localStorage.getItem("hello.persistent_markers") === "1";
markersToggle.addEventListener("change", () => {
  localStorage.setItem("hello.persistent_markers", markersToggle.checked ? "1" : "0");
});

const setModeEl = $<HTMLSelectElement>("set-mode");
setModeEl.addEventListener("change", () => void setMode(setModeEl.value as SkyCuaMode));
const setTts = $<HTMLInputElement>("set-tts");
setTts.addEventListener("change", () => void toggleTts(setTts.checked));

onHelloEvent((ev) => {
  if (ev.type === "step_telemetry") {
    rtts.push(ev.rtt_ms);
    frames.push({ step: ev.step, route: ev.route, diff: ev.diff_ratio });
    drawSparkline();
    renderRouting(ev.routing);
    renderFilmstrip();
    const badge = $("route-badge");
    badge.textContent = ev.route === "native" ? "SLOW REASONING" : "FAST PATH";
    badge.className = `badge ${ev.route === "native" ? "slow" : "ok"}`;
    $("episode-badge").textContent = `episode: ${ev.episode_id} · step: ${ev.step}`;
    if (ev.short_plan) $("plan-box").textContent = ev.short_plan;
  } else if (ev.type === "episode_state_changed") {
    $("episode-badge").textContent = `episode: ${ev.episode_id ?? "—"} · ${ev.state}`;
  } else if (ev.type === "voice_event") {
    appendVoice(ev.kind, ev.text);
  }
});

void getRuntimeFlags().then((flags) => {
  const sky = $("health-skycua");
  sky.textContent = `SkyCUA: ${flags.skycua_ready ? "ready" : "offline"}`;
  sky.className = `badge ${flags.skycua_ready ? "ok" : "bad"}`;
  const cpm = $("health-minicpm");
  cpm.textContent = `MiniCPM-o: ${flags.minicpm_ready ? "ready" : "offline"}`;
  cpm.className = `badge ${flags.minicpm_ready ? "ok" : "bad"}`;
  watchToggle.checked = flags.watch_only;
  setTts.checked = flags.tts_enabled;
  setModeEl.value = flags.mode;
  $<HTMLInputElement>("set-skycua-url").value = flags.skycua_url;
  $<HTMLSelectElement>("set-dialect").value = flags.minicpm_dialect;
  renderFilmstrip();
});