// Mock site "Mail": pure state logic, no DOM, no clock, no randomness.
// mocks/server.mjs imports this and serves api/state (view) and api/action (reduce).

const MESSAGE_FOLDERS = ["inbox", "archive", "spam", "trash"];

const CONTACTS = [
  { name: "Priya Shah", email: "priya@example.com" },
  { name: "Alex Kim", email: "alex@example.com" },
  { name: "Alex Moreno", email: "amoreno@example.com" },
  { name: "Sam Lee", email: "sam@example.com" },
  { name: "Jordan Blake", email: "jordan@example.com" },
  { name: "Dana Fox", email: "dana@example.com" },
  { name: "Morgan Ives", email: "morgan@example.com" },
  { name: "Riley Chen", email: "riley@example.com" },
];

// Fixed dates around 2026-12-20. Sent messages cycle through these so repeated
// sends get distinct, still deterministic timestamps.
const SENT_DATES = [
  "2026-12-21 09:05",
  "2026-12-21 11:42",
  "2026-12-22 08:30",
  "2026-12-22 15:10",
  "2026-12-23 10:15",
];

function message(id, from, fromEmail, subject, body, date, folder = "inbox", read = false) {
  return { id, from, fromEmail, subject, body, date, folder, read };
}

const BASE_MESSAGES = [
  message("m1", "Priya Shah", "priya@example.com", "Q4 report",
    "Hi,\n\nThe Q4 report is ready for review. The headline numbers are on page two and the appendix has the raw figures we pulled on Friday.\n\nCould you take a look before Monday's meeting? Happy to walk through anything that looks off.\n\nThanks,\nPriya",
    "2026-12-20 08:12"),
  message("m2", "Alex Kim", "alex@example.com", "Lunch on Friday?",
    "Hey, are you free for lunch on Friday around noon? There is a new noodle place near the office and I want to try it before it gets booked out with holiday parties.\n\nLet me know!\n\nAlex",
    "2026-12-19 12:02", "inbox", true),
  message("m3", "Alex Moreno", "amoreno@example.com", "Team offsite venue",
    "All,\n\nI put together three options for the January offsite: the lakeside lodge, the downtown co-working space, and the old rail museum. The lodge is cheapest, the museum is the most fun.\n\nPlease reply with your pick by Thursday.\n\nAlex Moreno",
    "2026-12-19 16:30"),
  message("m4", "Jordan Blake", "jordan@example.com", "Invoice 2214 for December",
    "Hello,\n\nInvoice 2214 for December's consulting hours is attached. Payment is due January 10 as usual.\n\nIf anything looks wrong, reply here and I will send a corrected copy.\n\nBest,\nJordan",
    "2026-12-19 09:05"),
  message("m5", "Sam Lee", "sam@example.com", "Weekend hike photos",
    "The hike was fantastic: seven miles, maybe two inches of snow, and the summit view was completely clear.\n\nI dropped the best twelve photos in the shared album. You are in four of them, including the one where I pushed you into the drift.\n\nSam",
    "2026-12-18 21:14", "inbox", true),
  message("m6", "Dana Fox", "dana@example.com", "Book club: December pick",
    "Reminder that we meet Sunday at 3 for the December pick. I brought spare copies for anyone who forgot theirs.\n\nAlso, nominations for January are open. Last year's mystery winner wants to host next.\n\nDana",
    "2026-12-18 12:40", "inbox", true),
  message("m7", "Priya Shah", "priya@example.com", "Slides for Monday",
    "Quick note: the slide deck for Monday is in the shared drive, folder Planning.\n\nPlease add your two slides by Friday noon so I can merge everything into one file.\n\nPriya",
    "2026-12-17 18:22", "inbox", true),
  message("m8", "Morgan Ives", "morgan@example.com", "Building maintenance window",
    "Hi everyone,\n\nBuilding maintenance has scheduled a water shut-off for Tuesday 8 to 10 AM. Please fill a jug before you leave on Monday.\n\nThanks for your patience,\nMorgan, facilities",
    "2026-12-17 10:03", "inbox", true),
  message("m9", "Riley Chen", "riley@example.com", "Basketball next week?",
    "We are trying to get a game going next Wednesday at the rec center, 7 PM.\n\nCan you make it? We need two more people or the gym gives the slot away.\n\nRiley",
    "2026-12-16 20:31"),
  message("m10", "Northwind Analytics", "news@northwind.example", "Your December analytics summary",
    "Your December summary is here: sessions up 12 percent month over month, and the average visit length held steady.\n\nThe full dashboard is available in your account. You are receiving this because you have an analytics account.\n\nThe Northwind team",
    "2026-12-16 06:00", "inbox", true),
  message("m11", "City Transit Alerts", "alerts@citytransit.example", "Holiday schedule changes",
    "Service changes over the holidays: lines 4, 12 and 30 run on a weekend schedule December 24 through January 1.\n\nNight owl routes are suspended December 25 and January 1.\n\nCity Transit",
    "2026-12-15 08:00", "inbox", true),
  message("m12", "Alex Kim", "alex@example.com", "Re: Lunch on Friday?",
    "Noon works great. I will grab us a table by the window.\n\nSee you Friday!\n\nAlex",
    "2026-12-19 13:47"),
  message("m13", "Sam Lee", "sam@example.com", "Wrong address, sorry!",
    "Sorry for the duplicate, I meant to send this to my brother and not the team list.\n\nFeel free to delete.\n\nSam",
    "2026-12-15 19:22", "trash", true),
  message("m14", "Dana Fox", "dana@example.com", "Receipt for the printing",
    "Here is the receipt for the workshop printing, as requested.\n\nThe total came to 42.50 including the spiral binding.\n\nDana",
    "2026-12-14 11:05", "archive", true),
  message("m15", "Lucky Draw Prizes", "prizes@luckydraw.example", "You have been selected for a cruise giveaway!",
    "Congratulations! Your email address was chosen in our daily drawing.\n\nClaim your all-inclusive seven day cruise before the offer expires.\n\nClick to claim now.",
    "2026-12-14 03:11", "spam", true),
];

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
  "open_message", "archive_message", "delete_message", "spam_message",
  "mark_unread", "send_message", "dismiss_popup", "dismiss_surprise",
  "close_late_bar",
];

function dropFirstFrom(options) {
  const v = options.drop_first;
  return typeof v === "string" && DROPPABLE.includes(v) ? v : null;
}

// The drop_first option: the first action of the named type is answered as a
// success — state-held dialogs close, no error shows — but no data changes.
// The log entry carries dropped: 1 so tests can see it; the view never does.
// Second and later actions of that type work normally. Dismissals only log
// when there is something to dismiss, so with nothing up the action is a
// no-op on success too and is not dropped either.
function dropResult(state, action) {
  if (state.dropFirst == null || action.type !== state.dropFirst) return null;
  if (state.log.some((e) => e && e.type === action.type && e.dropped === 1)) return null;
  if (action.type === "dismiss_popup" && state.popup !== true) return null;
  if (action.type === "dismiss_surprise" && state.surprise == null) return null;
  if (action.type === "close_late_bar" && !(state.lateBar >= 1)) return null;
  const patch =
    action.type === "dismiss_popup" ? { popup: false }
    : action.type === "dismiss_surprise" ? { surprise: null }
    : {};
  return { ...state, ...patch, log: [...state.log, { ...action, dropped: 1 }] };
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

// extraMessages come from scenario options and are untrusted: coerce every
// entry into a well-formed message instead of throwing.
function normalizeExtra(entry, index) {
  const src = entry && typeof entry === "object" ? entry : {};
  const str = (value, fallback) => (typeof value === "string" && value ? value : fallback);
  return message(
    str(src.id, `extra-${index + 1}`),
    str(src.from, "Unknown sender"),
    typeof src.fromEmail === "string" ? src.fromEmail : "",
    typeof src.subject === "string" ? src.subject : "(no subject)",
    typeof src.body === "string" ? src.body : "",
    str(src.date, "2026-12-19 09:00"),
    MESSAGE_FOLDERS.includes(src.folder) ? src.folder : "inbox",
    src.read === true,
  );
}

export function initialState(options) {
  const opts = options && typeof options === "object" ? options : {};
  const extra = Array.isArray(opts.extraMessages) ? opts.extraMessages : [];
  return {
    messages: [...BASE_MESSAGES.map((m) => ({ ...m })), ...extra.map(normalizeExtra)],
    sent: [],
    drafts: [],
    contacts: CONTACTS.map((c) => ({ ...c })),
    log: [],
    popup: opts.popup === true,
    slow: clampSlow(opts.slow),
    layout: opts.layout === "alt" ? "alt" : "default",
    surpriseAt: surpriseAtFrom(opts),
    surprise: null,
    lateBar: lateBarFrom(opts),
    barsShown: 0,
    dropFirst: dropFirstFrom(opts),
  };
}

// Every state change goes through commit: a fresh object plus a log entry that
// copies the action, so later edits to the caller's action object cannot leak in.
function commit(state, action, patch) {
  return { ...state, ...patch, log: [...state.log, { ...action }] };
}

function withMessage(state, action, id, update) {
  if (typeof id !== "string") return state;
  const index = state.messages.findIndex((m) => m.id === id);
  if (index === -1) return state;
  const messages = state.messages.map((m, i) => (i === index ? update(m) : m));
  return commit(state, action, { messages });
}

function sendMessage(state, action) {
  const to = Array.isArray(action.to)
    ? action.to.filter((x) => typeof x === "string")
    : typeof action.to === "string" && action.to
      ? [action.to]
      : [];
  const entry = {
    to,
    subject: typeof action.subject === "string" ? action.subject : "",
    body: typeof action.body === "string" ? action.body : "",
    replyTo: typeof action.replyTo === "string" ? action.replyTo : null,
    date: SENT_DATES[state.sent.length % SENT_DATES.length],
  };
  return commit(state, action, { sent: [...state.sent, entry] });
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

function apply(state, action) {
  switch (action.type) {
    case "open_message":
      return withMessage(state, action, action.id, (m) => ({ ...m, read: true }));
    case "archive_message":
      return withMessage(state, action, action.id, (m) => ({ ...m, folder: "archive" }));
    case "delete_message":
      return withMessage(state, action, action.id, (m) => ({ ...m, folder: "trash" }));
    case "spam_message":
      return withMessage(state, action, action.id, (m) => ({ ...m, folder: "spam" }));
    case "mark_unread":
      return withMessage(state, action, action.id, (m) => ({ ...m, read: false }));
    case "send_message":
      return sendMessage(state, action);
    case "dismiss_popup":
      return state.popup ? commit(state, action, { popup: false }) : state;
    case "dismiss_surprise":
      return state.surprise ? commit(state, action, { surprise: null }) : state;
    case "close_late_bar":
      // Closing the bar is a user click, so it goes into the log; the bar
      // itself is page-side, so no other field changes.
      return state.lateBar >= 1 ? commit(state, action, {}) : state;
    default:
      return state;
  }
}

export function reduce(state, action) {
  if (!state || typeof state !== "object" || !action || typeof action !== "object") return state;
  // A late bar appearance is not a user action: it is counted in barsShown and
  // nothing else changes. It never enters the log, so the surprise option and
  // any other counter of user actions stay exact.
  if (action.type === "late_bar_shown") {
    return { ...state, barsShown: (state.barsShown ?? 0) + 1 };
  }
  const dropped = dropResult(state, action);
  if (dropped) return withSurprise(dropped);
  return withSurprise(apply(state, action));
}

// Newest first. The fixed "YYYY-MM-DD HH:MM" strings sort lexicographically in
// chronological order, so no Date parsing is needed; equal dates keep their
// original order (Array#sort is stable).
const newestFirst = (a, b) => (a.date < b.date ? 1 : a.date > b.date ? -1 : 0);

// The page only sees this. It never contains the log (that is for the control port).
export function view(state) {
  return {
    messages: state.messages.map((m) => ({ ...m })).sort(newestFirst),
    sent: state.sent.map((s) => ({ ...s, to: [...s.to] })).sort(newestFirst),
    drafts: state.drafts.map((d) => ({ ...d })),
    contacts: state.contacts.map((c) => ({ ...c })),
    popup: state.popup === true,
    slow: state.slow,
    layout: state.layout,
    surprise: state.surprise ? { ...state.surprise } : null,
    lateBar: state.lateBar,
    barsShown: state.barsShown,
  };
}

/** Whether the page shows search results: only a folder view does. An opened message always wins over the
 *  text in the search box, so a click on a result opens it and Back returns to the results. */
export function showsSearchResults(route, query) {
  return route.kind === "folder" && query.trim() !== "";
}
