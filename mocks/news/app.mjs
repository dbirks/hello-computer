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

// The drop_first option names one action type whose first occurrence is
// accepted by the page but changes no state, as if the server lost the
// request. Only known action types can be named; anything else means off.
const DROPPABLE = [
  "accept_cookies", "reject_cookies", "save_cookie_choices", "subscribe_newsletter",
  "dismiss_newsletter", "dismiss_surprise", "dismiss_breaking", "close_late_bar",
  "open_article", "load_more", "save_article", "share_article", "post_comment",
];

function dropFirstFrom(options) {
  const v = options.drop_first;
  return typeof v === "string" && DROPPABLE.includes(v) ? v : null;
}

// The drop_first option: the first action of the named type is answered as a
// success, but no data changes — a saved bookmark or a subscription never
// appears for it. The log entry carries dropped: 1 so tests can see it; the
// view never does. Second and later actions of that type work normally.
// The newsletter popup lives in state, so a dropped subscribe or dismiss
// still closes it (the page must look exactly like a success) while the
// email itself is not stored. Dismissals only log when there is something
// to dismiss, so with nothing up the action is a no-op on success too and
// is not dropped either.
function dropResult(state, action) {
  if (state === null || typeof state !== "object" || Array.isArray(state)) return null;
  if (action === null || typeof action !== "object" || Array.isArray(action)) return null;
  if (state.dropFirst == null || action.type !== state.dropFirst) return null;
  const log = Array.isArray(state.log) ? state.log : [];
  if (log.some((e) => e && e.type === action.type && e.dropped === 1)) return null;
  if (action.type === "dismiss_surprise" && state.surprise == null) return null;
  if (action.type === "dismiss_breaking" && state.breaking === false) return null;
  if (action.type === "close_late_bar" && !(state.lateBar >= 1)) return null;
  const patch =
    action.type === "subscribe_newsletter" || action.type === "dismiss_newsletter"
      ? { newsletterDismissed: true }
      : action.type === "dismiss_surprise" ? { surprise: null }
      : action.type === "dismiss_breaking" ? { breaking: false }
      : {};
  return { ...state, ...patch, log: [...log, { ...action, dropped: 1 }] };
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

// The late_bar option slides a bar into the top of the content area after each
// of the first N view changes, so a click aimed at a row can land on the wrong
// one. The timing rules live here as pure logic: the page supplies the real
// timers, tests supply fake ones, and this module never waits on a clock.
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
    case "close_late_bar":
      // Closing the bar is a user click, so it goes into the log; the bar
      // itself is page-side, so no other field changes.
      return s.lateBar >= 1 ? commit({}) : state;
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
  // A late bar appearance is not a user action: it is counted in barsShown and
  // nothing else changes. It never enters the log, so the surprise option and
  // any other counter of user actions stay exact.
  if (
    state !== null && typeof state === "object" &&
    action !== null && typeof action === "object" &&
    action.type === "late_bar_shown"
  ) {
    return { ...state, barsShown: (state.barsShown ?? 0) + 1 };
  }
  const dropped = dropResult(state, action);
  return withSurprise(dropped ?? apply(state, action));
}

/** What the browser sees: the whole state except the action log, the
 *  surpriseAt and dropFirst settings (the page only needs to know whether a
 *  notice is up, and an option setting is not page content). */
export function view(state) {
  const { log, surpriseAt, dropFirst, ...rest } = state;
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
    lateBar: lateBarFrom(o),
    barsShown: 0,
    dropFirst: dropFirstFrom(o),
    log: [],
  };
}