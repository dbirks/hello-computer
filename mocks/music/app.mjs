// Tempo: a music-player mock. Pure state module: no Date.now, no Math.random,
// no mutation. initialState(options), reduce(state, action), view(state).
// state.log records every action that changed the state; view() leaves it out.

const TRACKS = [
  { id: "t1", title: "Velvet Static", artist: "Glass Coyote", album: "Afterglow Tapes", seconds: 214 },
  { id: "t2", title: "Neon Ferry", artist: "Glass Coyote", album: "Afterglow Tapes", seconds: 187 },
  { id: "t3", title: "Paper Lanterns", artist: "Glass Coyote", album: "Afterglow Tapes", seconds: 243 },
  { id: "t4", title: "Slow Comet", artist: "Glass Coyote", album: "Afterglow Tapes", seconds: 201 },
  { id: "t5", title: "Harbor Lights", artist: "June Marlowe", album: "Salt & Signal", seconds: 226 },
  { id: "t6", title: "Dry Season", artist: "June Marlowe", album: "Salt & Signal", seconds: 195 },
  { id: "t7", title: "Paper Lanterns", artist: "June Marlowe", album: "Salt & Signal", seconds: 232 },
  { id: "t8", title: "Night Bus", artist: "June Marlowe", album: "Salt & Signal", seconds: 178 },
  { id: "t9", title: "Copper Hymn", artist: "The Static Parade", album: "Parade Ground", seconds: 249 },
  { id: "t10", title: "Half Light", artist: "The Static Parade", album: "Parade Ground", seconds: 210 },
  { id: "t11", title: "Radio Rain", artist: "The Static Parade", album: "Parade Ground", seconds: 236 },
  { id: "t12", title: "Anthem for No One", artist: "The Static Parade", album: "Parade Ground", seconds: 262 },
  { id: "t13", title: "Violet Hour", artist: "Mira Vale", album: "Room Tone", seconds: 199 },
  { id: "t14", title: "Small Rooms", artist: "Mira Vale", album: "Room Tone", seconds: 221 },
  { id: "t15", title: "Paper Boats", artist: "Mira Vale", album: "Room Tone", seconds: 184 },
  { id: "t16", title: "Quiet Machinery", artist: "Mira Vale", album: "Room Tone", seconds: 240 },
  { id: "t17", title: "Dust Devil", artist: "Copper Field", album: "Open Range", seconds: 205 },
  { id: "t18", title: "Two Trains", artist: "Copper Field", album: "Open Range", seconds: 231 },
  { id: "t19", title: "Long Way South", artist: "Copper Field", album: "Open Range", seconds: 254 },
  { id: "t20", title: "Signal Fire", artist: "Copper Field", album: "Open Range", seconds: 218 },
  { id: "t21", title: "Lighthouse Keeper", artist: "Low Beacon", album: "Fog Signals", seconds: 227 },
  { id: "t22", title: "Fog Signals", artist: "Low Beacon", album: "Fog Signals", seconds: 193 },
  { id: "t23", title: "Salt Water", artist: "Low Beacon", album: "Fog Signals", seconds: 246 },
  { id: "t24", title: "Cartographer", artist: "Atlas Hour", album: "Map Rooms", seconds: 212 },
  { id: "t25", title: "Map Rooms", artist: "Atlas Hour", album: "Map Rooms", seconds: 238 },
  { id: "t26", title: "Northbound", artist: "Atlas Hour", album: "Map Rooms", seconds: 207 },
  { id: "t27", title: "Winterline", artist: "Fern & the Fades", album: "Almanac", seconds: 224 },
  { id: "t28", title: "Thistle", artist: "Fern & the Fades", album: "Almanac", seconds: 190 },
  { id: "t29", title: "Meadowlark", artist: "Fern & the Fades", album: "Almanac", seconds: 241 },
  { id: "t30", title: "Static Bloom", artist: "The Static Parade", album: "B-Sides & Rarities", seconds: 176 },
  { id: "t31", title: "Room Tone (Reprise)", artist: "Mira Vale", album: "B-Sides & Rarities", seconds: 165 },
  { id: "t32", title: "Open Range Radio", artist: "Copper Field", album: "B-Sides & Rarities", seconds: 203 },
];

const PLAYLISTS = [
  { id: "p1", name: "Late Night Drive", trackIds: ["t1", "t2", "t9", "t17", "t21", "t24", "t27", "t30"] },
  { id: "p2", name: "Sunday Morning", trackIds: ["t5", "t6", "t13", "t14", "t22", "t28"] },
  { id: "p3", name: "Deep Focus", trackIds: ["t2", "t5", "t9", "t11", "t13", "t16", "t17", "t20", "t22", "t24", "t25", "t28", "t30", "t31"] },
  { id: "p4", name: "Local Noise", trackIds: ["t3", "t10", "t11", "t19", "t25", "t31", "t32"] },
  { id: "p5", name: "Road Trip", trackIds: ["t4", "t7", "t8", "t12", "t15", "t18", "t23", "t26", "t29"] },
];

const DEFAULT_VOLUME = 70;
const REPEAT_ORDER = { off: "all", all: "one", one: "off" };

// Demo options every site understands (see mocks/*/app.mjs). The notice text is
// generic on purpose: no scenario's words may appear in a site.
const SURPRISE = { text: "Quick notice: a panel just appeared over part of the page. Close it to continue." };

// The slow option caps at 1500 ms so a scenario can never stall a run for long.
function clampSlow(value) {
  const n = Math.round(Number(value));
  if (!Number.isFinite(n) || n <= 0) return 0;
  return Math.min(1500, n);
}

function surpriseAtFrom(options) {
  const n = options.surprise;
  return Number.isInteger(n) && n >= 1 ? n : null;
}

// The drop_first option names one action type whose first occurrence is
// accepted by the page but changes no state, as if the server lost the
// request. Only known action types can be named; anything else means off.
const DROPPABLE = [
  "play-track", "toggle-play", "next-track", "previous-track", "toggle-shuffle",
  "cycle-repeat", "set-volume", "toggle-like", "add-to-queue", "add-to-playlist",
  "remove-from-playlist", "dismiss-surprise", "close-late-bar", "create-playlist",
];

function dropFirstFrom(options) {
  const v = options.drop_first;
  return typeof v === "string" && DROPPABLE.includes(v) ? v : null;
}

// The drop_first option: the first action of the named type is answered as a
// success — menus are page-side and close on click — but no data changes, so
// a filled heart or a playlist count never appears for it. The log entry
// carries dropped: 1 so tests can see it; the view never does. Second and
// later actions of that type work normally. Dismissals only log when there
// is something to dismiss, so with nothing up the action is a no-op on
// success too and is not dropped either.
function dropResult(state, action) {
  if (state.dropFirst == null || action.type !== state.dropFirst) return null;
  if (state.log.some((e) => e && e.type === action.type && e.dropped === 1)) return null;
  if (action.type === "dismiss-surprise" && state.surprise == null) return null;
  if (action.type === "close-late-bar" && !(state.lateBar >= 1)) return null;
  const patch = action.type === "dismiss-surprise" ? { surprise: null } : {};
  return { ...state, ...patch, log: [...state.log, { ...action, dropped: 1 }] };
}

// The late_bar option slides a bar into the top of the content area after each
// of the first N view changes, so a click aimed at a track row can land on the
// wrong one. The timing rules live here as pure logic: the page supplies the
// real timers, tests supply fake ones, and this module never waits on a clock.
export const LATE_BAR_DELAY_MS = 1100; // the bar appears this long after the view was drawn

function lateBarFrom(options) {
  const n = options.late_bar;
  return Number.isInteger(n) && n >= 1 && n <= 5 ? n : 0;
}

/**
 * Watches the views a page draws. Call viewChanged(limit, onShow) right after
 * every drawn view: the first `limit` changes each schedule one bar, and
 * onShow fires LATE_BAR_DELAY_MS later unless another view change comes first,
 * which cancels the pending bar without counting it. `limit` is the late_bar
 * option; 0 (off) never schedules anything. setTimer/clearTimer play the role
 * of setTimeout/clearTimeout.
 */
export function createLateBarTracker(setTimer, clearTimer) {
  let seen = 0;
  let timer = null;
  return {
    viewChanged(limit, onShow) {
      if (timer !== null) {
        clearTimer(timer);
        seen -= 1; // that bar never appeared, so the next view gets one
      }
      timer = null;
      if (!(Number.isInteger(limit) && limit >= 1) || seen >= limit) return false;
      seen += 1;
      timer = setTimer(() => {
        timer = null;
        onShow();
      }, LATE_BAR_DELAY_MS);
      return true;
    },
  };
}

function clampVolume(value) {
  const n = typeof value === "number" && Number.isFinite(value) ? value : DEFAULT_VOLUME;
  return Math.min(100, Math.max(0, Math.round(n)));
}

export function initialState(options = {}) {
  const opts = options && typeof options === "object" ? options : {};
  const np = opts.nowPlaying;
  const nowPlaying =
    np && typeof np === "object" && TRACKS.some((t) => t.id === np.trackId)
      ? { trackId: np.trackId, playing: Boolean(np.playing) }
      : null;
  return {
    tracks: TRACKS.map((t) => ({ ...t })),
    playlists: PLAYLISTS.map((p) => ({ ...p, trackIds: [...p.trackIds] })),
    liked: ["t2", "t13"],
    queue: ["t5", "t11", "t22"],
    nowPlaying,
    shuffle: false,
    repeat: "off",
    volume: clampVolume(opts.volume),
    slowMenu: Boolean(opts.slowMenu),
    slow: clampSlow(opts.slow),
    layout: opts.layout === "alt" ? "alt" : "default",
    surpriseAt: surpriseAtFrom(opts),
    surprise: null,
    lateBar: lateBarFrom(opts),
    barsShown: 0,
    dropFirst: dropFirstFrom(opts),
    log: [],
  };
}

function withLog(state, action, patch) {
  return { ...state, ...patch, log: [...state.log, action] };
}

const findTrack = (state, id) => state.tracks?.find((t) => t.id === id) ?? null;
const findPlaylist = (state, id) => state.playlists?.find((p) => p.id === id) ?? null;

// The surprise option raises the notice exactly once, right after the
// surpriseAt-th action has been logged. Pure: the count comes from the log,
// never from a clock.
function withSurprise(state) {
  if (!state || typeof state !== "object") return state;
  if (state.surpriseAt == null || state.surprise != null) return state;
  const count = Array.isArray(state.log) ? state.log.length : 0;
  if (count !== state.surpriseAt) return state;
  return { ...state, surprise: { ...SURPRISE } };
}

function apply(state, action) {
  switch (action.type) {
    case "play-track": {
      if (!findTrack(state, action.trackId)) return state;
      return withLog(state, action, { nowPlaying: { trackId: action.trackId, playing: true } });
    }
    case "toggle-play": {
      if (!state.nowPlaying) return state;
      return withLog(state, action, {
        nowPlaying: { ...state.nowPlaying, playing: !state.nowPlaying.playing },
      });
    }
    case "next-track":
    case "previous-track": {
      const dir = action.type === "next-track" ? 1 : -1;
      const np = state.nowPlaying;
      const queue = state.queue ?? [];
      const index = np ? queue.indexOf(np.trackId) : -1;
      if (!np || index === -1) return state;
      const nextId = queue[(index + dir + queue.length) % queue.length];
      return withLog(state, action, { nowPlaying: { trackId: nextId, playing: np.playing } });
    }
    case "toggle-shuffle":
      return withLog(state, action, { shuffle: !state.shuffle });
    case "cycle-repeat":
      return withLog(state, action, { repeat: REPEAT_ORDER[state.repeat] ?? "off" });
    case "set-volume": {
      if (typeof action.volume !== "number" || !Number.isFinite(action.volume)) return state;
      return withLog(state, action, { volume: clampVolume(action.volume) });
    }
    case "toggle-like": {
      if (!findTrack(state, action.trackId)) return state;
      const liked = state.liked.includes(action.trackId)
        ? state.liked.filter((id) => id !== action.trackId)
        : [...state.liked, action.trackId];
      return withLog(state, action, { liked });
    }
    case "add-to-queue": {
      if (!findTrack(state, action.trackId)) return state;
      return withLog(state, action, { queue: [...state.queue, action.trackId] });
    }
    case "add-to-playlist": {
      const playlist = findPlaylist(state, action.playlistId);
      if (!playlist || !findTrack(state, action.trackId)) return state;
      if (playlist.trackIds.includes(action.trackId)) return state;
      return withLog(state, action, {
        playlists: state.playlists.map((p) =>
          p.id === playlist.id ? { ...p, trackIds: [...p.trackIds, action.trackId] } : p,
        ),
      });
    }
    case "remove-from-playlist": {
      const playlist = findPlaylist(state, action.playlistId);
      if (!playlist || !playlist.trackIds.includes(action.trackId)) return state;
      return withLog(state, action, {
        playlists: state.playlists.map((p) =>
          p.id === playlist.id
            ? { ...p, trackIds: p.trackIds.filter((id) => id !== action.trackId) }
            : p,
        ),
      });
    }
    case "dismiss-surprise":
      return state.surprise ? withLog(state, action, { surprise: null }) : state;
    case "close-late-bar":
      // Closing the bar is a user click, so it goes into the log; the bar
      // itself is page-side, so no other field changes.
      return state.lateBar >= 1 ? withLog(state, action, {}) : state;
    case "create-playlist": {
      const name = typeof action.name === "string" ? action.name.trim() : "";
      if (!name) return state;
      const maxId = state.playlists.reduce(
        (max, p) => Math.max(max, Number(p.id.slice(1)) || 0),
        0,
      );
      return withLog(state, action, {
        playlists: [...state.playlists, { id: `p${maxId + 1}`, name, trackIds: [] }],
      });
    }
    default:
      return state;
  }
}

export function reduce(state, action) {
  if (!state || typeof state !== "object") return state;
  if (!action || typeof action !== "object" || Array.isArray(action)) return state;
  // A late bar appearance is not a user action: it is counted in barsShown and
  // nothing else changes. It never enters the log, so the surprise option and
  // any other counter of user actions stay exact.
  if (action.type === "late-bar-shown") {
    return { ...state, barsShown: (state.barsShown ?? 0) + 1 };
  }
  const dropped = dropResult(state, action);
  return withSurprise(dropped ?? apply(state, action));
}

export function view(state) {
  return {
    tracks: state.tracks.map((t) => ({ ...t })),
    playlists: state.playlists.map((p) => ({ ...p, trackIds: [...p.trackIds] })),
    liked: [...state.liked],
    queue: [...state.queue],
    nowPlaying: state.nowPlaying ? { ...state.nowPlaying } : null,
    shuffle: state.shuffle,
    repeat: state.repeat,
    volume: state.volume,
    slowMenu: state.slowMenu,
    slow: state.slow,
    layout: state.layout,
    surprise: state.surprise ? { ...state.surprise } : null,
    lateBar: state.lateBar,
    barsShown: state.barsShown,
  };
}