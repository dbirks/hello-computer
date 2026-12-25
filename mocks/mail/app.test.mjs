// Tests for the mail mock's pure logic: run with `node --test mocks/mail/app.test.mjs`.
import test from "node:test";
import assert from "node:assert/strict";
import { createLateBarTracker, initialState, LATE_BAR_DELAY_MS, reduce, showsSearchResults, view } from "./app.mjs";
import { listHtml } from "./views.js";

const REQUIRED_CONTACTS = [
  ["Priya Shah", "priya@example.com"],
  ["Alex Kim", "alex@example.com"],
  ["Alex Moreno", "amoreno@example.com"],
  ["Sam Lee", "sam@example.com"],
  ["Jordan Blake", "jordan@example.com"],
  ["Dana Fox", "dana@example.com"],
];

const EVERY_ACTION = [
  { type: "open_message", id: "m1" },
  { type: "archive_message", id: "m1" },
  { type: "delete_message", id: "m2" },
  { type: "spam_message", id: "m3" },
  { type: "mark_unread", id: "m5" },
  { type: "send_message", to: ["priya@example.com"], subject: "Hello", body: "Hi", replyTo: "m1" },
  { type: "send_message", to: "solo@example.com" }, // string instead of array
  { type: "send_message" }, // no fields at all
  { type: "dismiss_popup" },
  { type: "totally_unknown_action" },
];

function deepFreeze(obj) {
  if (obj && typeof obj === "object" && !Object.isFrozen(obj)) {
    Object.freeze(obj);
    for (const value of Object.values(obj)) deepFreeze(value);
  }
  return obj;
}

const find = (state, id) => state.messages.find((m) => m.id === id);

test("initialState has at least 14 messages, the required contacts and empty containers", () => {
  const state = initialState({});
  assert.ok(state.messages.length >= 14, `expected >=14 messages, got ${state.messages.length}`);
  const emails = state.contacts.map((c) => c.email);
  for (const [name, email] of REQUIRED_CONTACTS) {
    assert.ok(state.contacts.some((c) => c.name === name && c.email === email), `missing contact ${name}`);
  }
  assert.equal(new Set(emails).size, emails.length, "contact emails must be unique");
  assert.deepEqual(state.sent, []);
  assert.deepEqual(state.drafts, []);
  assert.deepEqual(state.log, []);
  assert.equal(state.popup, false);
  for (const m of state.messages) {
    assert.deepEqual(Object.keys(m).sort(), ["body", "date", "folder", "from", "fromEmail", "id", "read", "subject"]);
    assert.equal(typeof m.date, "string");
  }
});

test("initialState is deterministic", () => {
  assert.deepEqual(initialState({}), initialState({}));
});

test("options: popup and extraMessages", () => {
  assert.equal(view(initialState({ popup: true })).popup, true);
  const extra = initialState({
    extraMessages: [
      { id: "x1", from: "Test Sender", fromEmail: "test@example.com", subject: "Extra", body: "More mail", date: "2026-12-19 10:00", folder: "inbox", read: true },
      "not an object", // must not throw
      {}, // must not throw
    ],
  });
  assert.equal(extra.messages.length, initialState({}).messages.length + 3);
  const x1 = find(extra, "x1");
  assert.equal(x1.subject, "Extra");
  assert.equal(x1.read, true);
  assert.equal(find(extra, "extra-2").from, "Unknown sender");
});

test("view leaves out the log", () => {
  const v = view(initialState({}));
  assert.equal("log" in v, false);
  assert.ok(Array.isArray(v.messages));
  assert.ok(Array.isArray(v.contacts));
});

test("view returns every folder newest first, by date and time", () => {
  const state = initialState({
    extraMessages: [
      { id: "z1", from: "Late Sender", fromEmail: "late@example.com", subject: "Older", body: "", date: "2026-12-10 09:00" },
      { id: "z2", from: "Late Sender", fromEmail: "late@example.com", subject: "Newest", body: "", date: "2026-12-25 23:59" },
    ],
  });
  const v = view(state);
  const dates = v.messages.map((m) => m.date);
  assert.deepEqual(dates, [...dates].sort().reverse(), "messages must be newest first");
  // Time of day matters, not just the calendar day.
  const dec19 = v.messages.filter((m) => m.date.startsWith("2026-12-19")).map((m) => m.id);
  assert.deepEqual(dec19, ["m3", "m12", "m2", "m4"], "16:30 before 13:47 before 12:02 before 09:05");
  // Each folder, viewed on its own, is newest first too.
  for (const folder of ["inbox", "archive", "spam", "trash"]) {
    const inFolder = v.messages.filter((m) => m.folder === folder).map((m) => m.date);
    assert.deepEqual(inFolder, [...inFolder].sort().reverse(), `${folder} not sorted`);
  }
  // Sent messages sort the same way: the later send comes first.
  let s = reduce(initialState({}), { type: "send_message", to: ["a@example.com"], subject: "one", body: "" });
  s = reduce(s, { type: "send_message", to: ["b@example.com"], subject: "two", body: "" });
  const sentDates = view(s).sent.map((e) => e.date);
  assert.deepEqual(sentDates, [...sentDates].sort().reverse());
  assert.equal(sentDates[0], "2026-12-21 11:42");
});

test("open_message marks the message read and logs the action", () => {
  const before = initialState({});
  const unread = before.messages.find((m) => !m.read);
  const after = reduce(before, { type: "open_message", id: unread.id });
  assert.equal(find(after, unread.id).read, true);
  assert.equal(find(before, unread.id).read, false, "old state must not change");
  assert.equal(after.log.length, 1);
  assert.equal(after.log[0].type, "open_message");
});

test("archive, delete and spam move messages between folders", () => {
  const state = initialState({});
  assert.equal(reduce(state, { type: "archive_message", id: "m1" }).messages.find((m) => m.id === "m1").folder, "archive");
  assert.equal(reduce(state, { type: "delete_message", id: "m1" }).messages.find((m) => m.id === "m1").folder, "trash");
  assert.equal(reduce(state, { type: "spam_message", id: "m1" }).messages.find((m) => m.id === "m1").folder, "spam");
});

test("mark_unread clears the read flag", () => {
  const state = initialState({});
  const read = state.messages.find((m) => m.read);
  assert.equal(reduce(state, { type: "mark_unread", id: read.id }).messages.find((m) => m.id === read.id).read, false);
});

test("send_message appends to sent with recipients, subject, body and replyTo", () => {
  const state = initialState({});
  const after = reduce(state, {
    type: "send_message",
    to: ["priya@example.com", "alex@example.com"],
    subject: "Report ready",
    body: "Attached.",
    replyTo: "m1",
  });
  assert.equal(after.sent.length, 1);
  assert.deepEqual(after.sent[0].to, ["priya@example.com", "alex@example.com"]);
  assert.equal(after.sent[0].subject, "Report ready");
  assert.equal(after.sent[0].body, "Attached.");
  assert.equal(after.sent[0].replyTo, "m1");
  assert.equal(typeof after.sent[0].date, "string");
  assert.equal(after.log.length, 1);
});

test("send_message coerces odd input instead of throwing", () => {
  const state = initialState({});
  assert.deepEqual(reduce(state, { type: "send_message", to: "solo@example.com" }).sent[0].to, ["solo@example.com"]);
  const empty = reduce(state, { type: "send_message" });
  assert.deepEqual(empty.sent[0].to, []);
  assert.equal(empty.sent[0].subject, "");
  assert.equal(empty.sent[0].replyTo, null);
  const junk = reduce(state, { type: "send_message", to: [1, null, "ok@example.com"], subject: 42 });
  assert.deepEqual(junk.sent[0].to, ["ok@example.com"]);
  assert.equal(junk.sent[0].subject, "");
});

test("dismiss_popup turns the popup off once, then leaves state alone", () => {
  const state = initialState({ popup: true });
  const after = reduce(state, { type: "dismiss_popup" });
  assert.equal(after.popup, false);
  assert.equal(state.popup, true);
  assert.equal(reduce(after, { type: "dismiss_popup" }), after);
});

test("unknown actions and malformed input return the state unchanged", () => {
  const state = initialState({});
  assert.equal(reduce(state, { type: "totally_unknown_action" }), state);
  assert.equal(reduce(state, null), state);
  assert.equal(reduce(state, undefined), state);
  assert.equal(reduce(state, "send_message"), state);
  assert.equal(reduce(state, { type: 42 }), state);
  assert.equal(reduce(state, { type: "open_message" }), state, "missing id");
  assert.equal(reduce(state, { type: "open_message", id: "no-such-message" }), state);
  assert.equal(reduce(state, { type: "delete_message", id: 7 }), state, "non-string id");
});

test("reduce is pure: frozen input survives every action, old state never changes", () => {
  const state = deepFreeze(initialState({ popup: true }));
  const snapshot = structuredClone(state);
  for (const action of EVERY_ACTION) {
    const next = reduce(state, action); // would throw if reduce mutated frozen data
    assert.ok(next && typeof next === "object");
  }
  assert.deepEqual(state, snapshot, "input state must be untouched");
});

test("reduce never uses a clock or randomness", () => {
  const realNow = Date.now;
  const realRandom = Math.random;
  Date.now = () => {
    throw new Error("Date.now must not be used");
  };
  Math.random = () => {
    throw new Error("Math.random must not be used");
  };
  try {
    const state = initialState({});
    for (const action of EVERY_ACTION) reduce(state, action);
  } finally {
    Date.now = realNow;
    Math.random = realRandom;
  }
});
// --- demo options: slow, layout, surprise (off by default) --------------------------------

test("demo options are off by default", () => {
  const state = initialState({});
  assert.equal(state.slow, 0);
  assert.equal(state.layout, "default");
  assert.equal(state.surpriseAt, null);
  assert.equal(state.surprise, null);
});

test("demo options validate: slow clamps to 0..1500, layout only accepts alt, surprise a positive integer", () => {
  assert.equal(initialState({ slow: 900 }).slow, 900);
  assert.equal(initialState({ slow: 5000 }).slow, 1500, "slow caps at 1500");
  assert.equal(initialState({ slow: -10 }).slow, 0);
  assert.equal(initialState({ slow: "soon" }).slow, 0);
  assert.equal(initialState({ layout: "alt" }).layout, "alt");
  assert.equal(initialState({ layout: "wide" }).layout, "default");
  assert.equal(initialState({ surprise: 3 }).surpriseAt, 3);
  assert.equal(initialState({ surprise: 0 }).surpriseAt, null);
  assert.equal(initialState({ surprise: 2.5 }).surpriseAt, null);
  assert.equal(initialState({ surprise: "3" }).surpriseAt, null);
});

test("the surprise notice appears right after the n-th action, once, and stays gone after dismissal", () => {
  let state = initialState({ surprise: 2 });
  state = reduce(state, { type: "open_message", id: "m1" });
  assert.equal(state.surprise, null, "not after one action");
  state = reduce(state, { type: "open_message", id: "m2" });
  assert.ok(state.surprise, "the notice is up after the second action");
  assert.equal(typeof state.surprise.text, "string");
  assert.ok(state.surprise.text.length > 0);
  state = reduce(state, { type: "dismiss_surprise" });
  assert.equal(state.surprise, null, "dismissal clears it");
  state = reduce(state, { type: "open_message", id: "m3" });
  assert.equal(state.surprise, null, "it never comes back");
  // Dismissing without a notice changes nothing, not even by reference.
  assert.equal(reduce(state, { type: "dismiss_surprise" }), state);
});

test("the view carries slow, layout and the surprise notice, and reduce stays pure", () => {
  const seed = initialState({ slow: 400, layout: "alt", surprise: 1 });
  const frozenSeed = JSON.stringify(seed);
  const v0 = view(seed);
  assert.equal(v0.slow, 400);
  assert.equal(v0.layout, "alt");
  assert.equal(v0.surprise, null);
  const state = reduce(seed, { type: "open_message", id: "m1" });
  assert.equal(JSON.stringify(seed), frozenSeed, "the input state was not touched");
  const v1 = view(state);
  assert.ok(v1.surprise);
  assert.equal(v1.surprise.text, state.surprise.text);
});

// --- demo option: late_bar (off by default) --------------------------------

// A fake clock for the tracker: it records scheduled callbacks instead of
// waiting, so the tests drive time by hand.
function fakeTimers() {
  const scheduled = new Map();
  let nextId = 1;
  return {
    set(fn, ms) {
      const id = nextId++;
      scheduled.set(id, { fn, ms });
      return id;
    },
    clear(id) {
      scheduled.delete(id);
    },
    fireLast() {
      const ids = [...scheduled.keys()];
      if (ids.length === 0) return;
      const id = ids[ids.length - 1];
      const entry = scheduled.get(id);
      scheduled.delete(id);
      entry.fn();
    },
    delays() {
      return [...scheduled.values()].map((e) => e.ms);
    },
    pending() {
      return scheduled.size;
    },
  };
}

test("late_bar is off by default and only accepts whole numbers 1 to 5", () => {
  const plain = initialState({});
  assert.equal(plain.lateBar, 0);
  assert.equal(plain.barsShown, 0);
  for (const junk of [0, -1, 6, 2.5, "3", null, undefined, {}, true]) {
    assert.deepEqual(initialState({ late_bar: junk }), plain, `late_bar ${String(junk)} must stay off`);
  }
  for (const n of [1, 2, 3, 4, 5]) {
    assert.equal(initialState({ late_bar: n }).lateBar, n);
  }
});

test("with the option off the state and the rendered list are exactly as before", () => {
  const plain = initialState({});
  const on = initialState({ late_bar: 3 });
  const listHtmlOf = (s) => listHtml(view(s), "inbox", null, new Set());
  assert.equal(listHtmlOf(on), listHtmlOf(plain), "the option must not touch the list markup");
  assert.ok(!listHtmlOf(on).includes("late-bar"), "the bar is page-side, never in the list");
  assert.deepEqual(view(on).lateBar, 3);
  assert.equal(view(on).barsShown, 0);
});

test("at most N bars appear, each 1100 ms after the view was drawn", () => {
  assert.equal(LATE_BAR_DELAY_MS, 1100);
  const timers = fakeTimers();
  let shows = 0;
  const tracker = createLateBarTracker(timers.set, timers.clear);
  for (let i = 0; i < 7; i += 1) {
    assert.equal(timers.delays().every((ms) => ms === 1100), true);
    tracker.viewChanged(3, () => {
      shows += 1;
    });
    timers.fireLast(); // let the bar appear before the next view change
  }
  assert.equal(shows, 3, "only the first three view changes get a bar");
  assert.equal(timers.pending(), 0);
});

test("a view change before the timer cancels that bar without counting it", () => {
  const timers = fakeTimers();
  let shows = 0;
  const tracker = createLateBarTracker(timers.set, timers.clear);
  tracker.viewChanged(3, () => {
    shows += 1;
  });
  assert.equal(timers.pending(), 1, "the first view change schedules one bar");
  tracker.viewChanged(3, () => {
    shows += 1;
  }); // the user changes the view before 1100 ms are over
  assert.equal(timers.pending(), 1, "the cancelled bar is gone, the new one is scheduled");
  timers.fireLast();
  assert.equal(shows, 1, "the cancelled bar never appeared");
  for (let i = 0; i < 4; i += 1) {
    tracker.viewChanged(3, () => {
      shows += 1;
    });
    timers.fireLast();
  }
  assert.equal(shows, 3, "a cancelled bar does not use up one of the three");
});

test("a late bar appearance touches only barsShown and is not a user action", () => {
  let state = initialState({ late_bar: 3 });
  state = reduce(state, { type: "open_message", id: "m1" });
  const before = structuredClone(state);
  const after = reduce(state, { type: "late_bar_shown" });
  assert.equal(after.barsShown, before.barsShown + 1);
  assert.equal(after.log.length, before.log.length, "the user action count stays the same");
  delete after.barsShown;
  delete before.barsShown;
  assert.deepEqual(after, before, "no other field changed");
  // The input state is untouched, even frozen.
  const frozen = deepFreeze(state);
  reduce(frozen, { type: "late_bar_shown" });
});

test("closing the bar logs a user action and changes nothing else", () => {
  const state = initialState({ late_bar: 3 });
  const after = reduce(state, { type: "close_late_bar" });
  assert.equal(after.log.length, 1);
  assert.equal(after.log[0].type, "close_late_bar");
  assert.equal(after.barsShown, state.barsShown);
  assert.deepEqual(after.messages, state.messages);
  assert.deepEqual(after.sent, state.sent);
  // With the option off there is no bar to close, not even a log entry.
  const plain = initialState({});
  assert.equal(reduce(plain, { type: "close_late_bar" }), plain);
});

test("bar appearances do not count for the surprise option", () => {
  let state = initialState({ late_bar: 3, surprise: 2 });
  state = reduce(state, { type: "open_message", id: "m1" });
  state = reduce(state, { type: "late_bar_shown" }); // not a user action
  state = reduce(state, { type: "open_message", id: "m2" }); // the second user action
  assert.ok(state.surprise, "surprise still fires after the second user action");
  assert.equal(state.barsShown, 1);
});

// --- demo option: drop_first (off by default) ----------------------------------------

test("drop_first is off by default and rejects junk values", () => {
  assert.equal(initialState({}).dropFirst, null);
  assert.equal(initialState({ drop_first: 42 }).dropFirst, null);
  assert.equal(initialState({ drop_first: "open_message" }).dropFirst, "open_message");
  assert.equal(initialState({ drop_first: "not_an_action" }).dropFirst, null);
  assert.equal(initialState({ drop_first: null }).dropFirst, null);
  assert.equal(initialState({ drop_first: ["open_message"] }).dropFirst, null);
});

test("drop_first drops the first matching action, the second works", () => {
  const send = { type: "send_message", to: ["alex@example.com"], subject: "Hi", body: "There" };
  let state = initialState({ drop_first: "send_message" });
  const viewBefore = view(state);
  state = reduce(state, send);
  // No data changed and the page cannot tell: the view is identical.
  assert.equal(state.sent.length, 0);
  assert.deepEqual(view(state), viewBefore);
  // The drop is only visible in the log, never on the page.
  assert.equal(state.log.length, 1);
  assert.equal(state.log[0].type, "send_message");
  assert.equal(state.log[0].dropped, 1);
  assert.equal(view(state).log, undefined);
  // The second send of the same type works normally.
  state = reduce(state, send);
  assert.equal(state.sent.length, 1);
  assert.equal(state.log.length, 2);
  assert.equal(state.log[1].dropped, undefined);
  // And so does every later one: only the first is dropped.
  state = reduce(state, send);
  assert.equal(state.sent.length, 2);
});

test("drop_first leaves other action types untouched", () => {
  let state = initialState({ drop_first: "send_message" });
  state = reduce(state, { type: "open_message", id: "m1" }); // another type works
  assert.equal(state.messages.find((m) => m.id === "m1").read, true);
  state = reduce(state, { type: "send_message", to: ["sam@example.com"], subject: "a", body: "b" });
  assert.equal(state.sent.length, 0, "the first send is still dropped");
  state = reduce(state, { type: "archive_message", id: "m2" }); // another type works
  assert.equal(state.messages.find((m) => m.id === "m2").folder, "archive");
  state = reduce(state, { type: "send_message", to: ["sam@example.com"], subject: "a", body: "b" });
  assert.equal(state.sent.length, 1, "the second send works");
});

test("a dropped dismissal still closes the dialog it would close", () => {
  // The what's-new dialog lives in state, so the drop keeps the page looking
  // like a success: the dialog closes, the log records the drop.
  let state = initialState({ popup: true, drop_first: "dismiss_popup" });
  state = reduce(state, { type: "dismiss_popup" });
  assert.equal(state.popup, false);
  assert.equal(state.log[0].dropped, 1);
  // With the option off the same dismissal is a normal action.
  const plain = initialState({ popup: true });
  assert.equal(reduce(plain, { type: "dismiss_popup" }).popup, false);
});

test("a message opened from the search results is shown, not the results", () => {
  assert.equal(showsSearchResults({ kind: "folder", folder: "inbox" }, "riley"), true);
  assert.equal(showsSearchResults({ kind: "folder", folder: "inbox" }, "  "), false);
  assert.equal(showsSearchResults({ kind: "message", id: "m9" }, "riley"), false);
  assert.equal(showsSearchResults({ kind: "sent", id: 0 }, "riley"), false);
});
