// Tempo: the sticky bottom player bar and the right-hand queue panel.
// The bar is built once; updatePlayer() only touches dynamic bits so that
// dragging the volume slider is never interrupted by a re-render.

import { svg, esc, formatTime, heroColor } from "./views.js";

let els = null;

export function createPlayer(root) {
  root.innerHTML = `
    <div class="player-now" id="player-now"></div>
    <div class="player-center">
      <div class="player-buttons">
        <button class="icon-btn" data-action="toggle-shuffle" data-focus-key="shuffle" data-label="Shuffle button" aria-label="Shuffle" aria-pressed="false">${svg("shuffle")}</button>
        <button class="icon-btn" data-action="previous" data-focus-key="previous" data-label="Previous button" aria-label="Previous">${svg("prev")}</button>
        <button class="icon-btn play-main" data-action="toggle-play" data-focus-key="play" data-label="Play/pause button" aria-label="Play">${svg("play")}</button>
        <button class="icon-btn" data-action="next" data-focus-key="next" data-label="Next button" aria-label="Next">${svg("next")}</button>
        <button class="icon-btn" data-action="cycle-repeat" data-focus-key="repeat" data-label="Repeat button" aria-label="Repeat" aria-pressed="false">${svg("repeat")}<span class="repeat-badge" hidden>1</span></button>
      </div>
      <div class="player-progress">
        <span class="progress-time" id="progress-elapsed">0:00</span>
        <div class="progress-track"><div class="progress-fill" id="progress-fill" style="width:0%"></div></div>
        <span class="progress-time" id="progress-total">0:00</span>
      </div>
    </div>
    <div class="player-right">
      <button class="icon-btn" data-action="toggle-queue" data-focus-key="queue" data-label="Queue button" aria-label="Queue" aria-pressed="false">${svg("queue")}</button>
      <span class="volume-icon">${svg("volume")}</span>
      <input type="range" min="0" max="100" step="1" data-action="volume" data-focus-key="volume" data-label="Volume slider" aria-label="Volume" />
    </div>`;
  els = {
    now: root.querySelector("#player-now"),
    play: root.querySelector('[data-action="toggle-play"]'),
    shuffle: root.querySelector('[data-action="toggle-shuffle"]'),
    repeat: root.querySelector('[data-action="cycle-repeat"]'),
    repeatBadge: root.querySelector(".repeat-badge"),
    queueBtn: root.querySelector('[data-action="toggle-queue"]'),
    elapsed: root.querySelector("#progress-elapsed"),
    fill: root.querySelector("#progress-fill"),
    total: root.querySelector("#progress-total"),
    volume: root.querySelector('[data-action="volume"]'),
  };
}

// Playback has no clock, so the progress position is a fixed function of the
// track id: it never moves on its own and is the same after every reload.
function progressFraction(trackId) {
  const n = Number(trackId.replace(/\D/g, "")) || 1;
  return ((n * 37) % 97) / 97;
}

export function updatePlayer(state, queueOpen) {
  if (!els) return;
  const np = state.nowPlaying;
  const track = np ? state.tracks.find((t) => t.id === np.trackId) : null;
  if (track) {
    els.now.innerHTML = `
      <span class="now-cover" style="background:${heroColor(track.id)}">${svg("note")}</span>
      <span class="now-text">
        <span class="now-title">${esc(track.title)}</span>
        <span class="now-artist">${esc(track.artist)}</span>
      </span>`;
  } else {
    els.now.innerHTML = '<span class="now-empty">Nothing playing yet</span>';
  }
  els.play.innerHTML = svg(np?.playing ? "pause" : "play");
  els.play.setAttribute("aria-label", np?.playing ? "Pause" : "Play");
  els.shuffle.classList.toggle("active", state.shuffle);
  els.shuffle.setAttribute("aria-pressed", String(state.shuffle));
  els.repeat.classList.toggle("active", state.repeat !== "off");
  els.repeat.setAttribute("aria-pressed", String(state.repeat !== "off"));
  els.repeatBadge.hidden = state.repeat !== "one";
  els.queueBtn.classList.toggle("active", queueOpen);
  els.queueBtn.setAttribute("aria-pressed", String(queueOpen));
  if (track) {
    const frac = progressFraction(track.id);
    els.fill.style.width = `${Math.round(frac * 100)}%`;
    els.elapsed.textContent = formatTime(Math.round(track.seconds * frac));
    els.total.textContent = formatTime(track.seconds);
  } else {
    els.fill.style.width = "0%";
    els.elapsed.textContent = "0:00";
    els.total.textContent = "0:00";
  }
  if (Number(els.volume.value) !== state.volume) els.volume.value = String(state.volume);
}

export function renderQueue(state, open) {
  const root = document.getElementById("queue");
  root.hidden = !open;
  if (!open) {
    root.innerHTML = "";
    return;
  }
  const items = state.queue
    .map((id, i) => {
      const track = state.tracks.find((t) => t.id === id);
      if (!track) return "";
      const current = state.nowPlaying?.trackId === id;
      return `
      <div class="queue-item${current ? " is-playing" : ""}">
        <span class="queue-index">${
          current
            ? '<span class="eq" aria-hidden="true"><i></i><i></i><i></i></span>'
            : i + 1
        }</span>
        <span class="queue-text">
          <span class="queue-title">${esc(track.title)}</span>
          <span class="queue-artist">${esc(track.artist)}</span>
        </span>
        ${current ? '<span class="queue-now">Now playing</span>' : ""}
      </div>`;
    })
    .join("");
  root.innerHTML = `
    <div class="queue-head">
      <h2>Queue</h2>
      <button class="icon-btn" data-action="queue-close" data-focus-key="queue-close" data-label="Close queue button" aria-label="Close queue">${svg("close")}</button>
    </div>
    <div class="queue-list" data-scroll="queue-list">
      ${
        items ||
        '<p class="empty">Queue is empty. Open the menu on a track and choose “Add to queue”.</p>'
      }
    </div>`;
}