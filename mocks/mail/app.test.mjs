// Tests for the mail mock's pure logic: run with `node --test mocks/mail/app.test.mjs`.
import test from "node:test";
import assert from "node:assert/strict";
import { initialState, reduce, view } from "./app.mjs";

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
