// Tempo: rendering helpers - icons, sidebar, and the four routes.

const ICONS = {
  home: '<path d="M3 10.5L12 3l9 7.5"/><path d="M5 9.5V21h5v-6h4v6h5V9.5"/>',
  search: '<circle cx="11" cy="11" r="7"/><path d="M21 21l-4.3-4.3"/>',
  library: '<path d="M5 4v16M10 4v16"/><path d="M14.5 5.6l4.4-1.2 3.6 15.5-4.4 1.2z"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  play: '<path d="M8 5v14l11-7z"/>',
  pause: '<path d="M7 5h3.5v14H7zM13.5 5H17v14h-3.5z"/>',
  prev: '<path d="M7 5h2v14H7zM19 5v14l-9-7z"/>',
  next: '<path d="M15 5h2v14h-2zM5 5v14l9-7z"/>',
  shuffle:
    '<path d="M16 3h5v5"/><path d="M4 20L21 3"/><path d="M21 16v5h-5"/><path d="M15 15l6 6"/><path d="M4 4l5 5"/>',
  repeat:
    '<path d="M17 1l4 4-4 4"/><path d="M3 11V9a4 4 0 0 1 4-4h14"/><path d="M7 23l-4-4 4-4"/><path d="M21 13v2a4 4 0 0 1-4 4H3"/>',
  heart:
    '<path d="M20.8 4.6a5.5 5.5 0 0 0-7.8 0L12 5.7l-1-1.1a5.5 5.5 0 0 0-7.8 7.8l1.1 1L12 21.2l7.7-7.8 1.1-1a5.5 5.5 0 0 0 0-7.8z"/>',
  "heart-filled":
    '<path d="M20.8 4.6a5.5 5.5 0 0 0-7.8 0L12 5.7l-1-1.1a5.5 5.5 0 0 0-7.8 7.8l1.1 1L12 21.2l7.7-7.8 1.1-1a5.5 5.5 0 0 0 0-7.8z"/>',
  dots: '<circle cx="12" cy="5" r="1.7"/><circle cx="12" cy="12" r="1.7"/><circle cx="12" cy="19" r="1.7"/>',
  queue: '<path d="M3 6h13M3 12h13M3 18h7"/><circle cx="17.5" cy="17.5" r="2.5"/><path d="M20 17.5V9l-3.5 1"/>',
  close: '<path d="M6 6l12 12M18 6L6 18"/>',
  clock: '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>',
  note: '<path d="M9 18V5l10-2v13"/><circle cx="6.5" cy="18" r="2.5"/><circle cx="16.5" cy="16" r="2.5"/>',
  chevron: '<path d="M9 6l6 6-6 6"/>',
  volume: '<path d="M4 9v6h4l5 4V5L8 9H4z"/><path d="M16.5 8.5a5 5 0 0 1 0 7"/>',
};

const FILLED = new Set(["play", "pause", "prev", "next", "dots", "heart-filled"]);

export function svg(name, cls = "") {
  const filled = FILLED.has(name);
  const style = filled
    ? 'fill="currentColor"'
    : 'fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"';
  return `<svg class="icon ${cls}" viewBox="0 0 24 24" ${style} aria-hidden="true">${ICONS[name]}</svg>`;
}

export function esc(text) {
  return String(text)
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

export function formatTime(seconds) {
  const m = Math.floor(seconds / 60);
  const s = seconds % 60;
  return `${m}:${String(s).padStart(2, "0")}`;
}

function formatLong(seconds) {
  const h = Math.floor(seconds / 3600);
  const m = Math.round((seconds % 3600) / 60);
  if (h > 0) return `${h} hr ${m} min`;
  return `${m} min`;
}

const HERO_COLORS = ["#5b3a8e", "#2e6b46", "#8a3b3b", "#3b5a8a", "#8a6d3b", "#3a6b6b", "#6b3a5b"];

export function heroColor(id) {
  let sum = 0;
  for (const ch of id) sum += ch.codePointAt(0);
  return HERO_COLORS[sum % HERO_COLORS.length];
}

export function renderSidebar(state, route) {
  const navItems = [
    ["home", "Home", "#/", route.name === "home"],
    ["search", "Search", "#/search", route.name === "search"],
    ["library", "Your Library", "#/library", route.name === "library" || route.name === "playlist"],
  ];
  const nav = navItems
    .map(
      ([icon, label, href, active]) =>
        `<a class="nav-item${active ? " active" : ""}" href="${href}" data-label="${label}">${svg(icon)}<span>${label}</span></a>`,
    )
    .join("");
  const playlists = state.playlists
    .map(
      (p) => `
    <button class="playlist-item${route.id === p.id ? " active" : ""}" data-action="navigate" data-href="#/playlist/${p.id}" data-label="Open playlist ${esc(p.name)}">
      <span class="playlist-thumb" style="background:${heroColor(p.id)}">${svg("note")}</span>
      <span class="playlist-item-text">
        <span class="playlist-item-name">${esc(p.name)}</span>
        <span class="playlist-item-sub">Playlist · ${p.trackIds.length} songs</span>
      </span>
    </button>`,
    )
    .join("");
  document.getElementById("sidebar").innerHTML = `
    <div class="logo">${svg("note")}<span>Tempo</span></div>
    <nav class="nav" aria-label="Main">${nav}</nav>
    <div class="sidebar-box">
      <div class="sidebar-box-head">
        <span>Playlists</span>
        <button class="icon-btn" data-action="new-playlist" data-label="New playlist button" aria-label="New playlist">${svg("plus")}</button>
      </div>
      <div class="playlist-list" data-scroll="playlist-list">${playlists}</div>
    </div>`;
}

function trackRow(state, track, index, playlistId = null) {
  const liked = state.liked.includes(track.id);
  const playing = state.nowPlaying?.trackId === track.id;
  const name = `${track.title} by ${track.artist}`;
  const scope = playlistId ? ` data-playlist-id="${playlistId}"` : "";
  return `
    <div class="track-row${playing ? " is-playing" : ""}">
      <div class="cell cell-index">
        ${playing ? '<span class="eq" aria-hidden="true"><i></i><i></i><i></i></span>' : `<span class="index-num">${index + 1}</span>`}
        <button class="icon-btn row-play" data-action="play-track" data-track-id="${track.id}" data-label="Play ${esc(name)}" aria-label="Play ${esc(name)}">${svg("play")}</button>
      </div>
      <div class="cell cell-title">${esc(track.title)}</div>
      <div class="cell cell-artist">${esc(track.artist)}</div>
      <div class="cell cell-album">${esc(track.album)}</div>
      <div class="cell cell-length">${formatTime(track.seconds)}</div>
      <div class="cell cell-actions">
        <button class="icon-btn row-like${liked ? " liked" : ""}" data-action="toggle-like" data-track-id="${track.id}" data-label="${liked ? "Unlike" : "Like"} ${esc(name)}" aria-label="${liked ? "Unlike" : "Like"} ${esc(name)}" aria-pressed="${liked}">${svg(liked ? "heart-filled" : "heart")}</button>
        <button class="icon-btn row-menu-btn" data-action="open-menu" data-track-id="${track.id}"${scope} data-label="More options for ${esc(name)}" aria-label="More options for ${esc(name)}">${svg("dots")}</button>
      </div>
    </div>`;
}

function tableHead() {
  return `
    <div class="table-head" aria-hidden="true">
      <span class="cell cell-index">#</span>
      <span class="cell cell-title">Title</span>
      <span class="cell cell-artist">Artist</span>
      <span class="cell cell-album">Album</span>
      <span class="cell cell-length">${svg("clock")}</span>
      <span class="cell cell-actions"></span>
    </div>`;
}

function renderHome(state) {
  const cards = state.playlists
    .map(
      (p) => `
    <button class="playlist-card" data-action="navigate" data-href="#/playlist/${p.id}" data-label="Open playlist ${esc(p.name)}">
      <span class="card-cover" style="background:${heroColor(p.id)}">${svg("note")}</span>
      <span class="card-name">${esc(p.name)}</span>
      <span class="card-sub">${p.trackIds.length} songs</span>
    </button>`,
    )
    .join("");
  return `
    <header class="page-head"><h1>Welcome back</h1><p class="muted">Jump back into your playlists</p></header>
    <section class="card-grid" aria-label="Playlists">${cards}</section>`;
}

function renderLibrary(state) {
  const items = state.playlists
    .map(
      (p) => `
    <button class="library-item" data-action="navigate" data-href="#/playlist/${p.id}" data-label="Open playlist ${esc(p.name)}">
      <span class="playlist-thumb" style="background:${heroColor(p.id)}">${svg("note")}</span>
      <span class="playlist-item-text">
        <span class="playlist-item-name">${esc(p.name)}</span>
        <span class="playlist-item-sub">Playlist · ${p.trackIds.length} songs</span>
      </span>
    </button>`,
    )
    .join("");
  return `
    <header class="page-head"><h1>Your Library</h1><p class="muted">Everything you have saved</p></header>
    <div class="library-list">${items}</div>`;
}

function renderSearch(state, ctx) {
  const query = ctx.searchQuery.trim();
  const q = query.toLowerCase();
  const matches = q
    ? state.tracks.filter((t) =>
        [t.title, t.artist, t.album].some((v) => v.toLowerCase().includes(q)),
      )
    : [];
  let results;
  if (!q) {
    results = '<p class="empty">Search for songs, artists or albums.</p>';
  } else if (matches.length === 0) {
    results = `<p class="empty">No results for “${esc(query)}”. Try a different title, artist or album.</p>`;
  } else {
    results = matches.map((t, i) => trackRow(state, t, i)).join("");
  }
  const count = q
    ? `<p class="result-count">${matches.length} result${matches.length === 1 ? "" : "s"} for “${esc(query)}”</p>`
    : "";
  return `
    <div class="search-bar">
      ${svg("search")}
      <input type="search" placeholder="Search songs, artists, albums" data-focus-key="search-input" data-label="Search input" value="${esc(ctx.searchQuery)}" autocomplete="off" />
    </div>
    ${count}
    ${tableHead()}
    <div class="track-list">${results}</div>`;
}

function renderPlaylist(state, route) {
  const playlist = state.playlists.find((p) => p.id === route.id);
  if (!playlist) {
    return `
      <div class="not-found">
        <h1>Playlist not found</h1>
        <p><a href="#/" data-label="Back to home link">Back to home</a></p>
      </div>`;
  }
  const tracks = playlist.trackIds
    .map((id) => state.tracks.find((t) => t.id === id))
    .filter(Boolean);
  const total = tracks.reduce((sum, t) => sum + t.seconds, 0);
  const rows = tracks.length
    ? tracks.map((t, i) => trackRow(state, t, i, playlist.id)).join("")
    : `<div class="empty-state">
        <p class="empty">This playlist is empty.</p>
        <a class="btn btn-primary empty-cta" href="#/search" data-label="Find songs for this playlist link">Find songs</a>
      </div>`;
  return `
    <div class="playlist-hero" style="--hero:${heroColor(playlist.id)}">
      <div class="hero-cover">${svg("note")}</div>
      <div class="hero-text">
        <div class="hero-kind">Playlist</div>
        <h1 class="hero-title">${esc(playlist.name)}</h1>
        <div class="hero-sub">${tracks.length} songs · ${formatLong(total)}</div>
      </div>
    </div>
    ${tableHead()}
    <div class="track-list">${rows}</div>`;
}

export function renderMain(state, route, ctx) {
  switch (route.name) {
    case "search":
      return renderSearch(state, ctx);
    case "library":
      return renderLibrary(state);
    case "playlist":
      return renderPlaylist(state, route);
    default:
      return renderHome(state);
  }
}