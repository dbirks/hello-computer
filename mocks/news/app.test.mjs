import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createLateBarTracker, initialState, LATE_BAR_DELAY_MS, reduce, view, SECTIONS, GRID_INITIAL, GRID_STEP } from "./app.mjs";

function deepFreeze(value) {
  if (value !== null && typeof value === "object" && !Object.isFrozen(value)) {
    Object.freeze(value);
    for (const item of Object.values(value)) deepFreeze(item);
  }
  return value;
}

const ANY_ID = "a07"; // an unranked grid article
const LEAD_ID = "a01";

test("initialState: shape, article count, fields", () => {
  const state = initialState({});
  assert.ok(state.articles.length >= 24, `expected at least 24 articles, got ${state.articles.length}`);
  assert.equal(new Set(state.articles.map((a) => a.id)).size, state.articles.length);
  for (const a of state.articles) {
    assert.ok(SECTIONS.includes(a.section), `bad section ${a.section}`);
    assert.ok(a.title.length > 0 && a.byline.length > 0);
    assert.match(a.date, /^December \d+, 2026$/, "dates are fixed strings around 2026-12-20");
    assert.ok(Array.isArray(a.paragraphs) && a.paragraphs.length >= 6, `${a.id} needs 6+ paragraphs`);
    assert.ok(a.paragraphs.every((p) => typeof p === "string" && p.length > 0));
    assert.ok(a.mostReadRank === null || Number.isInteger(a.mostReadRank));
  }
  const ranks = state.articles.map((a) => a.mostReadRank).filter((r) => r !== null).sort();
  assert.deepEqual(ranks, [1, 2, 3, 4, 5], "exactly one article per Most-read rank 1..5");
  assert.equal(state.cookies, null);
  assert.equal(state.newsletter, null);
  assert.equal(state.newsletterDismissed, false);
  assert.deepEqual(state.saved, []);
  assert.deepEqual(state.shared, []);
  assert.deepEqual(state.comments, []);
  assert.deepEqual(state.visited, []);
  assert.equal(state.loadedPages, 1);
  assert.equal(state.breaking, true);
  assert.deepEqual(state.log, []);
});

test("initialState is deterministic", () => {
  assert.deepEqual(initialState({}), initialState({}));
});

test("options: cookiesAlreadySet, noPopup, noBreaking", () => {
  const c = initialState({ cookiesAlreadySet: true });
  assert.deepEqual(c.cookies, { analytics: true, ads: true, personalisation: true });
  const n = initialState({ noPopup: true });
  assert.equal(n.newsletterDismissed, true);
  assert.equal(n.cookies, null, "noPopup does not set cookies");
  const b = initialState({ noBreaking: true });
  assert.equal(b.breaking, false);
  const none = initialState({});
  assert.equal(none.cookies, null);
  assert.equal(none.newsletterDismissed, false);
  assert.equal(none.breaking, true);
});

test("accept_cookies sets all three true", () => {
  const next = reduce(initialState({}), { type: "accept_cookies" });
  assert.deepEqual(next.cookies, { analytics: true, ads: true, personalisation: true });
  assert.equal(next.log.length, 1);
});

test("reject_cookies sets all three false", () => {
  const next = reduce(initialState({}), { type: "reject_cookies" });
  assert.deepEqual(next.cookies, { analytics: false, ads: false, personalisation: false });
});

test("save_cookie_choices stores the chosen switches", () => {
  const cookies = { analytics: false, ads: true, personalisation: false };
  const next = reduce(initialState({}), { type: "save_cookie_choices", cookies });
  assert.deepEqual(next.cookies, cookies);
});

test("save_cookie_choices without a cookies object changes nothing", () => {
  const state = initialState({});
  for (const cookies of [undefined, null, "yes", 42, []]) {
    assert.equal(reduce(state, { type: "save_cookie_choices", cookies }), state);
  }
});

test("subscribe_newsletter trims the email and dismisses the popup", () => {
  const next = reduce(initialState({}), { type: "subscribe_newsletter", email: "  reader@example.com " });
  assert.equal(next.newsletter, "reader@example.com");
  assert.equal(next.newsletterDismissed, true);
});

test("subscribe_newsletter with a bad email changes nothing", () => {
  const state = initialState({});
  for (const email of [undefined, null, "", "   ", 42, {}]) {
    assert.equal(reduce(state, { type: "subscribe_newsletter", email }), state);
  }
});

test("dismiss_newsletter only sets the flag", () => {
  const next = reduce(initialState({}), { type: "dismiss_newsletter" });
  assert.equal(next.newsletterDismissed, true);
  assert.equal(next.newsletter, null);
});

test("dismiss_breaking turns the breaking bar off once", () => {
  const state = initialState({});
  const next = reduce(state, { type: "dismiss_breaking" });
  assert.equal(next.breaking, false);
  assert.equal(reduce(next, { type: "dismiss_breaking" }), next, "already off: unchanged");
});

test("open_article records a first visit and ignores repeats and unknown ids", () => {
  const state = initialState({});
  const once = reduce(state, { type: "open_article", id: ANY_ID });
  assert.deepEqual(once.visited, [ANY_ID]);
  assert.equal(reduce(once, { type: "open_article", id: ANY_ID }), once, "second visit is a no-op");
  assert.equal(reduce(state, { type: "open_article", id: "nope" }), state);
  assert.equal(reduce(state, { type: "open_article" }), state);
  assert.equal(reduce(state, { type: "open_article", id: 7 }), state);
});

test("load_more adds one batch until the grid pool is exhausted", () => {
  const state = initialState({});
  const pool = state.articles.filter((a) => a.mostReadRank === null && a.id !== LEAD_ID).length;
  assert.equal(pool, 24);
  let next = state;
  let clicks = 0;
  while (next.loadedPages < 1 + Math.ceil((pool - GRID_INITIAL) / GRID_STEP)) {
    const after = reduce(next, { type: "load_more" });
    assert.notEqual(after, next, `load_more should apply while batch ${next.loadedPages} < pool`);
    next = after;
    clicks += 1;
  }
  assert.equal(next.loadedPages, 4);
  assert.equal(clicks, 3);
  assert.equal(reduce(next, { type: "load_more" }), next, "no more stories to load");
});

test("save_article toggles an id on and off", () => {
  const state = initialState({});
  const on = reduce(state, { type: "save_article", id: ANY_ID });
  assert.deepEqual(on.saved, [ANY_ID]);
  const off = reduce(on, { type: "save_article", id: ANY_ID });
  assert.deepEqual(off.saved, []);
  assert.equal(reduce(state, { type: "save_article", id: "nope" }), state);
  assert.equal(reduce(state, { type: "save_article" }), state);
});

test("share_article records every share with its channel", () => {
  const state = initialState({});
  const s1 = reduce(state, { type: "share_article", id: ANY_ID, via: "copy-link" });
  const s2 = reduce(s1, { type: "share_article", id: ANY_ID, via: "email" });
  assert.deepEqual(s2.shared, [
    { id: ANY_ID, via: "copy-link" },
    { id: ANY_ID, via: "email" },
  ]);
  assert.equal(reduce(state, { type: "share_article", id: ANY_ID, via: "carrier-pigeon" }), state);
  assert.equal(reduce(state, { type: "share_article", id: "nope", via: "email" }), state);
});

test("post_comment appends articleId and trimmed text", () => {
  const state = initialState({});
  const next = reduce(state, { type: "post_comment", articleId: ANY_ID, text: "  Well reported.  " });
  assert.deepEqual(next.comments, [{ articleId: ANY_ID, text: "Well reported." }]);
  for (const text of [undefined, null, "", "   ", 42]) {
    assert.equal(reduce(state, { type: "post_comment", articleId: ANY_ID, text }), state);
  }
  assert.equal(reduce(state, { type: "post_comment", articleId: "nope", text: "hi" }), state);
});

test("unknown actions, odd payloads and broken actions leave the state alone", () => {
  const state = initialState({});
  const odd = [
    { type: "launch_missiles" },
    {},
    { type: 42 },
    null,
    undefined,
    "accept_cookies",
    42,
    [],
    true,
  ];
  for (const action of odd) {
    assert.equal(reduce(state, action), state, `expected unchanged for ${JSON.stringify(action)}`);
  }
});

test("reduce never throws and never mutates, even on a deep-frozen state", () => {
  const state = deepFreeze(initialState({}));
  const before = JSON.stringify(state);
  const actions = [
    { type: "accept_cookies" },
    { type: "reject_cookies" },
    { type: "save_cookie_choices", cookies: { analytics: true, ads: false, personalisation: true } },
    { type: "subscribe_newsletter", email: "reader@example.com" },
    { type: "dismiss_newsletter" },
    { type: "dismiss_breaking" },
    { type: "open_article", id: ANY_ID },
    { type: "load_more" },
    { type: "save_article", id: ANY_ID },
    { type: "share_article", id: ANY_ID, via: "email" },
    { type: "post_comment", articleId: ANY_ID, text: "hello" },
    { type: "bogus" },
    null,
    42,
  ];
  for (const action of actions) {
    const next = reduce(state, action);
    assert.equal(JSON.stringify(state), before, "input state must not change");
    assert.ok(next !== null && typeof next === "object");
  }
  // A real (unfrozen) state behaves the same.
  const live = initialState({});
  const liveBefore = JSON.stringify(live);
  reduce(live, { type: "post_comment", articleId: ANY_ID, text: "hi" });
  assert.equal(JSON.stringify(live), liveBefore);
});

test("reduce never throws on a broken state object", () => {
  const broken = [null, undefined, 42, "state", [], {}];
  for (const state of broken) {
    for (const action of [{ type: "load_more" }, { type: "open_article", id: ANY_ID }, null]) {
      assert.doesNotThrow(() => reduce(state, action));
    }
  }
});

test("view exposes everything except the log", () => {
  const state = initialState({});
  const v = view(state);
  assert.equal("log" in v, false);
  assert.deepEqual(Object.keys(v).sort(), [
    "articles", "barsShown", "breaking", "comments", "cookies", "lateBar", "layout", "loadedPages",
    "newsletter", "newsletterDismissed", "saved", "shared", "slow", "surprise", "visited",
  ].sort());
  const next = view(reduce(state, { type: "open_article", id: ANY_ID }));
  assert.equal("log" in next, false);
  assert.deepEqual(next.visited, [ANY_ID]);
});

test("app source uses no clock and no randomness", async () => {
  for (const file of ["./app.mjs", "./data.mjs"]) {
    const src = await readFile(new URL(file, import.meta.url), "utf8");
    assert.doesNotMatch(src, /Date\.now|Math\.random|new Date\(/, `${file} must be deterministic`);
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
  state = reduce(state, { type: "accept_cookies" });
  assert.equal(state.surprise, null, "not after one action");
  state = reduce(state, { type: "open_article", id: ANY_ID });
  assert.ok(state.surprise, "the notice is up after the second action");
  assert.equal(typeof state.surprise.text, "string");
  assert.ok(state.surprise.text.length > 0);
  state = reduce(state, { type: "dismiss_surprise" });
  assert.equal(state.surprise, null, "dismissal clears it");
  state = reduce(state, { type: "open_article", id: "a08" });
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
  const state = reduce(seed, { type: "accept_cookies" });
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

test("with the option off the state is exactly as before, and the view never carries bar markup", () => {
  const plain = initialState({});
  const on = initialState({ late_bar: 3 });
  // The bar is page-side: the view only gains the two bookkeeping fields, so
  // everything a render reads from it is byte for byte the same.
  const strip = (v) => {
    const { barsShown, lateBar, ...rest } = v;
    return rest;
  };
  assert.deepEqual(strip(view(on)), strip(view(plain)));
  const json = JSON.stringify(view(on));
  assert.ok(!json.includes("late-bar"), "no bar markup in the view");
  assert.ok(!json.includes("Scheduled maintenance"), "no bar text in the view");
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
  state = reduce(state, { type: "accept_cookies" });
  const before = structuredClone(state);
  const after = reduce(state, { type: "late_bar_shown" });
  assert.equal(after.barsShown, before.barsShown + 1);
  assert.equal(after.log.length, before.log.length, "the user action count stays the same");
  delete after.barsShown;
  delete before.barsShown;
  assert.deepEqual(after, before, "no other field changed");
  const frozen = deepFreeze(state);
  reduce(frozen, { type: "late_bar_shown" });
});

test("closing the bar logs a user action and changes nothing else", () => {
  const state = initialState({ late_bar: 3 });
  const after = reduce(state, { type: "close_late_bar" });
  assert.equal(after.log.length, 1);
  assert.equal(after.log[0].type, "close_late_bar");
  assert.equal(after.barsShown, state.barsShown);
  assert.deepEqual(after.articles, state.articles);
  assert.deepEqual(after.saved, state.saved);
  // With the option off there is no bar to close, not even a log entry.
  const plain = initialState({});
  assert.equal(reduce(plain, { type: "close_late_bar" }), plain);
});

test("bar appearances do not count for the surprise option", () => {
  let state = initialState({ late_bar: 3, surprise: 2 });
  state = reduce(state, { type: "accept_cookies" });
  state = reduce(state, { type: "late_bar_shown" }); // not a user action
  state = reduce(state, { type: "open_article", id: ANY_ID }); // the second user action
  assert.ok(state.surprise, "surprise still fires after the second user action");
  assert.equal(state.barsShown, 1);
});

// --- demo option: drop_first (off by default) ----------------------------------------

test("drop_first is off by default and rejects junk values", () => {
  assert.equal(initialState({}).dropFirst, null);
  assert.equal(initialState({ drop_first: 42 }).dropFirst, null);
  assert.equal(initialState({ drop_first: "save_article" }).dropFirst, "save_article");
  assert.equal(initialState({ drop_first: "not_an_action" }).dropFirst, null);
  assert.equal(initialState({ drop_first: null }).dropFirst, null);
  assert.equal(initialState({ drop_first: { save_article: true } }).dropFirst, null);
});

test("drop_first drops the first save, the second works, no trace on the page", () => {
  const save = { type: "save_article", id: ANY_ID };
  let state = initialState({ drop_first: "save_article" });
  const viewBefore = view(state);
  state = reduce(state, save);
  // No bookmark appeared and the view the page renders is identical.
  assert.deepEqual(state.saved, []);
  assert.deepEqual(view(state), viewBefore);
  assert.equal(state.log.length, 1);
  assert.equal(state.log[0].type, "save_article");
  assert.equal(state.log[0].dropped, 1);
  assert.equal(view(state).log, undefined);
  state = reduce(state, save);
  assert.deepEqual(state.saved, [ANY_ID]);
  assert.equal(state.log.length, 2);
  assert.equal(state.log[1].dropped, undefined);
  // Saving is a toggle: the next save would un-save, and it works normally.
  state = reduce(state, save);
  assert.deepEqual(state.saved, []);
});

test("drop_first leaves other action types untouched", () => {
  let state = initialState({ drop_first: "save_article" });
  state = reduce(state, { type: "accept_cookies" }); // another type works
  assert.ok(state.cookies);
  state = reduce(state, { type: "save_article", id: ANY_ID }); // first save: dropped
  assert.deepEqual(state.saved, []);
  state = reduce(state, { type: "open_article", id: ANY_ID }); // another type works
  assert.ok(state.visited.includes(ANY_ID));
  state = reduce(state, { type: "save_article", id: ANY_ID }); // second save: works
  assert.deepEqual(state.saved, [ANY_ID]);
});

test("a dropped subscribe closes the popup but does not subscribe", () => {
  // The newsletter popup lives in state, so the drop keeps the page looking
  // like a success: the popup closes, but the email is not stored.
  let state = initialState({ drop_first: "subscribe_newsletter" });
  state = reduce(state, { type: "accept_cookies" });
  state = reduce(state, { type: "subscribe_newsletter", email: "reader@example.com" });
  assert.equal(state.newsletterDismissed, true, "the popup closes as after a success");
  assert.equal(state.newsletter, null, "but nothing was subscribed");
  assert.equal(state.log[1].dropped, 1);
  state = reduce(state, { type: "subscribe_newsletter", email: "reader@example.com" });
  assert.equal(state.newsletter, "reader@example.com", "the retry subscribes");
});
