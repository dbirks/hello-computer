// Tempo: the row's three-dot menu. Page-only: never touches server state.
// With the slowMenu option the menu opens 600 ms after the button is clicked;
// clicking the same button again cancels a pending open or closes an open menu.

import { svg, esc } from "./views.js";

let menuEl = null;
let timer = null;
let anchor = null;

export function isMenuOpen() {
  return menuEl !== null || timer !== null;
}

// Removes the menu from the page without touching the anchor or the slow-open
// timer, so callers can swap one menu for another without toggling state.
function removeMenu() {
  if (menuEl) menuEl.remove();
  menuEl = null;
}

export function closeMenu() {
  clearTimeout(timer);
  timer = null;
  anchor = null;
  removeMenu();
}

export function openTrackMenu(button, state, trackId, playlistId) {
  const track = state.tracks.find((t) => t.id === trackId);
  if (!track) return;
  if (anchor === button) {
    closeMenu(); // toggle: closes an open menu or cancels a pending slow open
    return;
  }
  closeMenu();
  anchor = button;
  if (state.slowMenu) {
    timer = setTimeout(() => {
      timer = null;
      show(button, state, track, playlistId);
    }, 600);
  } else {
    show(button, state, track, playlistId);
  }
}

function show(button, state, track, playlistId) {
  const name = `${track.title} by ${track.artist}`;
  const playlist = playlistId
    ? state.playlists.find((p) => p.id === playlistId)
    : null;
  const canRemove = playlist && playlist.trackIds.includes(track.id);
  // The Back item reaches this function directly; never leave the old menu on
  // the page, or a second menu would stack on top of the first.
  removeMenu();
  menuEl = document.createElement("div");
  menuEl.className = "row-menu";
  menuEl.setAttribute("role", "menu");
  menuEl.innerHTML = `
    <button class="menu-item" data-action="add-to-queue" data-track-id="${track.id}" data-label="Add ${esc(name)} to queue" role="menuitem">Add to queue</button>
    <button class="menu-item" data-action="menu-playlists" data-label="Add ${esc(name)} to playlist submenu" role="menuitem">Add to playlist ${svg("chevron")}</button>
    ${
      canRemove
        ? `<button class="menu-item" data-action="remove-from-playlist" data-track-id="${track.id}" data-playlist-id="${playlist.id}" data-label="Remove ${esc(name)} from this playlist" role="menuitem">Remove from this playlist</button>`
        : ""
    }`;
  menuEl.addEventListener("click", (event) => {
    const item = event.target.closest(".menu-item");
    if (!item) return;
    const action = item.dataset.action;
    if (action !== "menu-playlists" && action !== "menu-back") return;
    // Swap the contents only after this click has finished bubbling. Replacing
    // the innerHTML now would detach the clicked button, and the document-level
    // handler in page.js would then find no .row-menu ancestor and close the
    // whole menu instead of showing the submenu (or Back).
    const opened = menuEl;
    setTimeout(() => {
      if (menuEl !== opened) return; // the menu was closed or replaced meanwhile
      if (action === "menu-playlists") showSubmenu(button, state, track, playlistId);
      else show(button, state, track, playlistId);
    }, 0);
  });
  document.body.append(menuEl);
  position(button);
}

function showSubmenu(button, state, track, playlistId) {
  const name = `${track.title} by ${track.artist}`;
  const items = state.playlists
    .map(
      (p) => `
    <button class="menu-item" data-action="add-to-playlist" data-track-id="${track.id}" data-playlist-id="${p.id}" data-label="Add ${esc(name)} to playlist ${esc(p.name)}" role="menuitem">${esc(p.name)}</button>`,
    )
    .join("");
  menuEl.innerHTML = `
    <button class="menu-item menu-back" data-action="menu-back" data-label="Back from playlist submenu" role="menuitem">Back</button>
    <div class="menu-sub-head">Add to playlist</div>
    ${items}`;
  position(button);
}

function position(button) {
  if (!menuEl) return;
  const rect = button.getBoundingClientRect();
  const width = menuEl.offsetWidth || 230;
  const height = menuEl.offsetHeight || 150;
  let left = rect.right - width;
  left = Math.max(8, Math.min(left, window.innerWidth - width - 8));
  let top = rect.bottom + 6;
  if (top + height > window.innerHeight - 8) top = rect.top - height - 6;
  menuEl.style.left = `${left}px`;
  menuEl.style.top = `${Math.max(8, top)}px`;
}