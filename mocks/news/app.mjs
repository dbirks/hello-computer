// The Daily Ledger mock: pure state module. No clock, no randomness, no mutation.
// `initialState(options)` builds the starting state, `reduce(state, action)` returns a new
// state (the same object back for anything it does not understand), and `view(state)` is what
// the browser is allowed to see: everything except `log`.
//
// State layout:
//   articles   all stories, fixed for the life of the mock
//   cookies    null until the visitor answers the banner, else {analytics, ads, personalisation}
//   newsletter null or the email the visitor subscribed with
//   newsletterDismissed  true once the popup was closed or a subscription made
//   saved      article ids the visitor saved (toggled)
//   shared     [{id, via}] every share action, "copy-link" or "email"
//   comments   [{articleId, text}]
//   visited    article ids opened at least once
//   loadedPages  how many batches of the front page have been loaded (starts at 1, +1 per load more)
//   breaking   false once the breaking-news bar has been dismissed (or with the noBreaking option)
//   log        every action that was applied, in order (never leaves the server)

import { ARTICLES } from "./data.mjs";

export const SECTIONS = ["World", "Business", "Tech", "Sports", "Weather"];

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

// The front page shows the lead story, six grid stories to start, and six more per "Load more"
// click, until the unranked grid pool (24 articles) runs out.
export const GRID_INITIAL = 6;
export const GRID_STEP = 6;

const GRID_POOL = ARTICLES.filter((a) => a.mostReadRank === null && a.id !== "a01");

function isArticleId(id, state) {
  return typeof id === "string" && state.articles.some((a) => a.id === id);
}

function trimmedString(value) {
  return typeof value === "string" && value.trim() !== "" ? value.trim() : null;
}

/** Tolerates a half-broken state object so reduce never throws on odd input. */
function safe(state) {
  if (state === null || typeof state !== "object" || Array.isArray(state)) return null;
  const list = (value) => (Array.isArray(value) ? value : []);
  return {
    ...state,
    articles: list(state.articles),
    visited: list(state.visited),
    saved: list(state.saved),
    shared: list(state.shared),
    comments: list(state.comments),
    log: list(state.log),
    loadedPages: Number.isFinite(state.loadedPages) ? state.loadedPages : 1,
  };
}

/** Applies one action. Unknown or invalid actions return the old state untouched. */
function apply(state, action) {
  const s = safe(state);
  if (s === null) return state;
  if (action === null || typeof action !== "object" || Array.isArray(action)) return state;
  const type = action.type;
  const commit = (patch) => ({ ...s, ...patch, log: [...s.log, action] });

  switch (type) {
    case "accept_cookies":
      return commit({ cookies: { analytics: true, ads: true, personalisation: true } });
    case "reject_cookies":
      return commit({ cookies: { analytics: false, ads: false, personalisation: false } });
    case "save_cookie_choices": {
      const c = action.cookies;
      if (c === null || typeof c !== "object" || Array.isArray(c)) return state;
      return commit({
        cookies: {
          analytics: Boolean(c.analytics),
          ads: Boolean(c.ads),
          personalisation: Boolean(c.personalisation),
        },
      });
    }
    case "subscribe_newsletter": {
      const email = trimmedString(action.email);
      if (email === null) return state;
      return commit({ newsletter: email, newsletterDismissed: true });
    }
    case "dismiss_newsletter":
      return commit({ newsletterDismissed: true });
    case "dismiss_surprise":
      return s.surprise ? commit({ surprise: null }) : state;
    case "dismiss_breaking":
      return s.breaking === false ? state : commit({ breaking: false });
    case "open_article": {
      if (!isArticleId(action.id, s) || s.visited.includes(action.id)) return state;
      return commit({ visited: [...s.visited, action.id] });
    }
    case "load_more": {
      const shown = GRID_INITIAL + (s.loadedPages - 1) * GRID_STEP;
      if (shown >= GRID_POOL.length) return state;
      return commit({ loadedPages: s.loadedPages + 1 });
    }
    case "save_article": {
      if (!isArticleId(action.id, s)) return state;
      const saved = s.saved.includes(action.id)
        ? s.saved.filter((id) => id !== action.id)
        : [...s.saved, action.id];
      return commit({ saved });
    }
    case "share_article": {
      if (!isArticleId(action.id, s)) return state;
      const via = trimmedString(action.via);
      if (via !== "copy-link" && via !== "email") return state;
      return commit({ shared: [...s.shared, { id: action.id, via }] });
    }
    case "post_comment": {
      if (!isArticleId(action.articleId, s)) return state;
      const text = trimmedString(action.text);
      if (text === null) return state;
      return commit({ comments: [...s.comments, { articleId: action.articleId, text }] });
    }
    default:
      return state;
  }
}

/** Applies one action and arms the demo surprise notice at the right moment. */
export function reduce(state, action) {
  return withSurprise(apply(state, action));
}

/** What the browser sees: the whole state except the action log and the
 *  surpriseAt setting (the page only needs to know whether a notice is up). */
export function view(state) {
  const { log, surpriseAt, ...rest } = state;
  return { ...rest, surprise: rest.surprise ? { ...rest.surprise } : null };
}

export function initialState(options = {}) {
  const o = options !== null && typeof options === "object" && !Array.isArray(options) ? options : {};
  return {
    articles: ARTICLES.map((a) => ({ ...a })),
    cookies: o.cookiesAlreadySet === true ? { analytics: true, ads: true, personalisation: true } : null,
    newsletter: null,
    newsletterDismissed: o.noPopup === true,
    saved: [],
    shared: [],
    comments: [],
    visited: [],
    loadedPages: 1,
    breaking: o.noBreaking !== true,
    slow: clampSlow(o.slow),
    layout: o.layout === "alt" ? "alt" : "default",
    surpriseAt: surpriseAtFrom(o),
    surprise: null,
    log: [],
  };
}