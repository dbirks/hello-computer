// Tempo: page shell. Owns the state copy from the server, the hash router,
// event delegation, the new-playlist dialog, and focus/scroll preservation
// across re-renders.

import { createLateBarTracker } from "./app.mjs";
import { renderSidebar, renderMain } from "./views.js";
import { createPlayer, updatePlayer, renderQueue } from "./player.js";
import { openTrackMenu, closeMenu, isMenuOpen } from "./menus.js";
import { captureUi, restoreUi } from "./focus.js";

let state = null;
let queueOpen = false;
let searchQuery = "";
let dialogOpen = false;
let slowTimer = null; // pending render of the slow demo option

// --- late_bar demo option ----------------------------------------------------
// After each of the first N view changes a 72 px bar slides in at the top of
// the content area and pushes the track list down, so a click aimed at a row
// can land on the wrong one. The timing rules come from the pure tracker in
// app.mjs; the page owns the DOM, the real timers and the POST that counts
// each appearance in the server's barsShown.
const LATE_BAR_TEXT = "Scheduled maintenance tonight at 23:00.";
const lateBarTracker = createLateBarTracker(setTimeout, clearTimeout);
let lateBarRouteKey = null; // the view the current bar belongs to (null: none seen)
let lateBarUp = false; // the bar is in the DOM for the current view

function lateBarElement() {
  const bar = document.createElement("div");
  bar.className = "late-bar";
  bar.setAttribute("role", "status");
  const text = document.createElement("span");
  text.className = "late-bar-text";
  text.textContent = LATE_BAR_TEXT;
  const close = document.createElement("button");
  close.type = "button";
  close.className = "late-bar-close";
  close.textContent = "x";
  close.setAttribute("aria-label", "Close notice");
  close.setAttribute("data-label", "Close notice button");
  close.addEventListener("click", closeLateBar);
  bar.append(text, close);
  return bar;
}

function removeLateBarElement() {
  $("#main").querySelector(".late-bar")?.remove();
}

// Called right after every drawn view. A new view cancels a pending bar and
// removes a shown one; a re-render of the same view (an action, a search)
// keeps the shown bar, which renderMain just wiped with its innerHTML.
function handleLateBar(routeKey) {
  if (routeKey === lateBarRouteKey) {
    const main = $("#main");
    if (lateBarUp && !main.querySelector(".late-bar")) main.prepend(lateBarElement());
    return;
  }
  lateBarRouteKey = routeKey;
  lateBarUp = false;
  lateBarTracker.viewChanged(Number(state?.lateBar) || 0, showLateBar);
}

// The bar POSTs count it in the server's barsShown; the server changes nothing
// else, so the page does not re-render from the answer.
async function lateBarAction(type) {
  try {
    const res = await fetch("api/action", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ type }),
    });
    state = await res.json();
  } catch {
    // server unreachable: keep the bar the page drew
  }
}

function showLateBar() {
  if (!state || lateBarUp) return;
  lateBarUp = true;
  $("#main").prepend(lateBarElement());
  lateBarAction("late-bar-shown");
}

function closeLateBar() {
  if (!lateBarUp) return;
  lateBarUp = false;
  removeLateBarElement(); // the content moves back up
  lateBarAction("close-late-bar"); // closing is a user action, so the server logs it
}

const $ = (selector) => document.querySelector(selector);

function currentRoute() {
  const hash = location.hash || "#/";
  const playlist = hash.match(/^#\/playlist\/([A-Za-z0-9_-]+)$/);
  if (playlist) return { name: "playlist", id: playlist[1] };
  if (hash === "#/search") return { name: "search" };
  if (hash === "#/library") return { name: "library" };
  return { name: "home" };
}

// --- rendering -----------------------------------------------------------

function render({ resetScroll = false } = {}) {
  const saved = captureUi();
  const route = currentRoute();
  // The alt layout moves the sidebar to the right; the grid columns follow.
  const alt = state.layout === "alt";
  document.body.classList.toggle("layout-alt", alt);
  // The queue panel is a real grid column so it never overlaps the track table.
  $(".layout").style.gridTemplateColumns = alt
    ? (queueOpen ? "1fr 260px 320px" : "1fr 260px")
    : (queueOpen ? "260px 1fr 320px" : "260px 1fr");
  renderSidebar(state, route);
  $("#main").innerHTML = renderMain(state, route, { searchQuery });
  updatePlayer(state, queueOpen);
  renderQueue(state, queueOpen);
  restoreUi(saved, resetScroll ? ["main"] : []);
  renderSurprise();
  handleLateBar(`${route.name}:${route.id ?? ""}`);
}

// The slow demo option: after a view change the main area shows a loading
// state for a while before the new content appears. The delay is page-only;
// the state has already arrived from the server.
function renderView(opts = {}) {
  clearTimeout(slowTimer);
  render(opts);
  const ms = Number(state?.slow) || 0;
  if (ms > 0) {
    $("#main").innerHTML =
      '<div class="loading-state" data-label="Loading state" role="status">Loading…</div>';
    slowTimer = setTimeout(() => render(opts), ms);
  }
}

// The surprise demo option raises a dismissible notice over part of the page.
// It is pure state, so it re-renders with everything else and is gone for good
// once dismissed.
function renderSurprise() {
  let panel = document.getElementById("surprise-notice");
  const notice = state?.surprise;
  if (!notice) {
    if (panel) panel.remove();
    return;
  }
  if (!panel) {
    panel = document.createElement("div");
    panel.id = "surprise-notice";
    panel.className = "surprise-notice";
    panel.setAttribute("role", "alert");
    panel.addEventListener("click", (event) => {
      if (event.target.closest('[data-label="Dismiss notice button"]')) {
        dispatch("dismiss-surprise");
      }
    });
    document.body.append(panel);
  }
  panel.innerHTML = `<p class="surprise-text"></p>
    <button type="button" data-label="Dismiss notice button">Close</button>`;
  panel.querySelector(".surprise-text").textContent = notice.text;
}

async function dispatch(type, extra = {}) {
  try {
    const res = await fetch("api/action", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ type, ...extra }),
    });
    state = await res.json();
  } catch {
    return; // server unreachable: keep the current view
  }
  renderView();
}

// --- new-playlist dialog --------------------------------------------------

function openPlaylistDialog() {
  dialogOpen = true;
  $("#overlay-root").innerHTML = `
    <div class="overlay" id="dialog-overlay">
      <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="dialog-title">
        <h2 id="dialog-title">New playlist</h2>
        <label class="dialog-label" for="playlist-name">Playlist name</label>
        <input id="playlist-name" class="dialog-input" type="text" placeholder="My mixtape"
          data-focus-key="playlist-name" data-label="Playlist name field" autocomplete="off" />
        <div class="dialog-buttons">
          <button class="btn btn-ghost" data-action="dialog-cancel" data-label="Cancel new playlist button">Cancel</button>
          <button class="btn btn-primary" data-action="dialog-create" data-label="Create playlist button">Create</button>
        </div>
      </div>
    </div>`;
  $("#playlist-name").focus();
}

function closePlaylistDialog() {
  dialogOpen = false;
  $("#overlay-root").innerHTML = "";
}

async function submitPlaylistDialog() {
  const input = $("#playlist-name");
  const name = input?.value.trim();
  if (!name) {
    input?.focus();
    return;
  }
  const countBefore = state.playlists.length;
  closePlaylistDialog();
  await dispatch("create-playlist", { name });
  const created = state.playlists[state.playlists.length - 1];
  if (created && state.playlists.length > countBefore) {
    location.hash = `#/playlist/${created.id}`;
  }
}

// --- event wiring ---------------------------------------------------------

document.addEventListener("click", (event) => {
  if (event.target.id === "dialog-overlay") {
    closePlaylistDialog();
    return;
  }
  const inMenu = event.target.closest(".row-menu");
  const el = event.target.closest("[data-action]");
  const action = el?.dataset?.action;
  if (isMenuOpen() && !inMenu && action !== "open-menu") closeMenu();
  if (!el) return;
  const { trackId, playlistId, href } = el.dataset;
  switch (action) {
    case "navigate":
      location.hash = href;
      break;
    case "play-track":
      dispatch("play-track", { trackId });
      break;
    case "toggle-play":
      dispatch("toggle-play");
      break;
    case "next":
      dispatch("next-track");
      break;
    case "previous":
      dispatch("previous-track");
      break;
    case "toggle-shuffle":
      dispatch("toggle-shuffle");
      break;
    case "cycle-repeat":
      dispatch("cycle-repeat");
      break;
    case "toggle-like":
      dispatch("toggle-like", { trackId });
      break;
    case "add-to-queue":
      closeMenu();
      dispatch("add-to-queue", { trackId });
      break;
    case "add-to-playlist":
      closeMenu();
      dispatch("add-to-playlist", { trackId, playlistId });
      break;
    case "remove-from-playlist":
      closeMenu();
      dispatch("remove-from-playlist", { trackId, playlistId });
      break;
    case "open-menu":
      openTrackMenu(el, state, trackId, playlistId ?? null);
      break;
    case "toggle-queue":
      queueOpen = !queueOpen;
      render();
      break;
    case "queue-close":
      queueOpen = false;
      render();
      break;
    case "new-playlist":
      openPlaylistDialog();
      break;
    case "dialog-create":
      submitPlaylistDialog();
      break;
    case "dialog-cancel":
      closePlaylistDialog();
      break;
  }
});

document.addEventListener("input", (event) => {
  const el = event.target;
  if (el.dataset?.focusKey === "search-input") {
    searchQuery = el.value;
    render(); // typing is page-only; the caret is restored afterwards
  }
});

document.addEventListener("change", (event) => {
  const el = event.target;
  if (el.dataset?.action === "volume") {
    dispatch("set-volume", { volume: Number(el.value) });
  }
});

document.addEventListener("keydown", (event) => {
  if (event.key === "Escape") {
    if (isMenuOpen()) closeMenu();
    else if (dialogOpen) closePlaylistDialog();
  }
  if (event.key === "Enter" && event.target.dataset?.focusKey === "playlist-name") {
    event.preventDefault();
    submitPlaylistDialog();
  }
});

window.addEventListener("hashchange", () => renderView({ resetScroll: true }));

// --- boot -------------------------------------------------------------------

async function boot() {
  createPlayer($("#player"));
  const res = await fetch("api/state");
  state = await res.json();
  renderView();
}

boot();