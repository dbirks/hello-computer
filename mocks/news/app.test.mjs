import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { initialState, reduce, view, SECTIONS, GRID_INITIAL, GRID_STEP } from "./app.mjs";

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
    "articles", "breaking", "comments", "cookies", "layout", "loadedPages",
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
