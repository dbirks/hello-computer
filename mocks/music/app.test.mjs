import assert from "node:assert/strict";
import { test } from "node:test";
import { createLateBarTracker, initialState, LATE_BAR_DELAY_MS, reduce, view } from "./app.mjs";
import { renderMain } from "./views.js";

function deepFreeze(value) {
  if (value && typeof value === "object" && !Object.isFrozen(value)) {
    Object.freeze(value);
    for (const v of Object.values(value)) deepFreeze(v);
  }
  return value;
}

const frozen = () => deepFreeze(initialState({}));

test("initialState defaults and data shape", () => {
  const state = initialState({});
  assert.equal(state.volume, 70);
  assert.equal(state.nowPlaying, null);
  assert.equal(state.shuffle, false);
  assert.equal(state.repeat, "off");
  assert.equal(state.slowMenu, false);
  assert.deepEqual(state.log, []);
  assert.ok(state.tracks.length >= 30, "at least 30 tracks");
  assert.equal(state.playlists.length, 5);
  // every playlist track id resolves to a real track
  for (const p of state.playlists) {
    for (const id of p.trackIds) assert.ok(state.tracks.some((t) => t.id === id));
  }
  // one playlist long enough to need scrolling
  assert.ok(state.playlists.some((p) => p.trackIds.length >= 12));
  // a shared title with different artists
  const titles = state.tracks.map((t) => t.title);
  const shared = titles.filter((t, i) => titles.indexOf(t) !== i);
  assert.ok(shared.length > 0, "two tracks share a title");
  for (const title of shared) {
    const artists = new Set(
      state.tracks.filter((t) => t.title === title).map((t) => t.artist),
    );
    assert.ok(artists.size > 1, "shared title has different artists");
  }
});

test("options set volume, nowPlaying and slowMenu", () => {
  const state = initialState({
    volume: 33,
    nowPlaying: { trackId: "t4", playing: true },
    slowMenu: true,
  });
  assert.equal(state.volume, 33);
  assert.deepEqual(state.nowPlaying, { trackId: "t4", playing: true });
  assert.equal(state.slowMenu, true);
});

test("options fall back safely on odd input", () => {
  assert.equal(initialState().volume, 70);
  assert.equal(initialState(null).volume, 70);
  assert.equal(initialState({ volume: "loud" }).volume, 70);
  assert.equal(initialState({ volume: 500 }).volume, 100);
  assert.equal(initialState({ volume: -5 }).volume, 0);
  assert.equal(initialState({ nowPlaying: { trackId: "ghost" } }).nowPlaying, null);
  assert.equal(initialState({ slowMenu: 1 }).slowMenu, true);
});

test("play-track and toggle-play", () => {
  let state = reduce(frozen(), { type: "play-track", trackId: "t1" });
  assert.deepEqual(state.nowPlaying, { trackId: "t1", playing: true });
  assert.equal(state.log.length, 1);
  state = reduce(state, { type: "toggle-play" });
  assert.deepEqual(state.nowPlaying, { trackId: "t1", playing: false });
  // nothing loaded: unchanged, and not logged
  const empty = initialState({});
  assert.equal(reduce(empty, { type: "toggle-play" }), empty);
});

test("next and previous walk the queue and wrap", () => {
  let state = initialState({ nowPlaying: { trackId: "t5", playing: true } });
  // default queue is [t5, t11, t22] with t5 first
  state = reduce(state, { type: "next-track" });
  assert.equal(state.nowPlaying.trackId, "t11");
  state = reduce(state, { type: "next-track" });
  assert.equal(state.nowPlaying.trackId, "t22");
  state = reduce(state, { type: "next-track" });
  assert.equal(state.nowPlaying.trackId, "t5", "wraps around");
  state = reduce(state, { type: "previous-track" });
  assert.equal(state.nowPlaying.trackId, "t22");
  // paused state stays paused while walking
  state = reduce(state, { type: "toggle-play" });
  state = reduce(state, { type: "next-track" });
  assert.equal(state.nowPlaying.playing, false);
  // track not in the queue: unchanged
  const alone = initialState({ nowPlaying: { trackId: "t1", playing: true } });
  assert.equal(reduce(alone, { type: "next-track" }), alone);
  assert.equal(reduce(alone, { type: "previous-track" }), alone);
});

test("toggle-shuffle and cycle-repeat", () => {
  let state = reduce(frozen(), { type: "toggle-shuffle" });
  assert.equal(state.shuffle, true);
  state = reduce(state, { type: "cycle-repeat" });
  assert.equal(state.repeat, "all");
  state = reduce(state, { type: "cycle-repeat" });
  assert.equal(state.repeat, "one");
  state = reduce(state, { type: "cycle-repeat" });
  assert.equal(state.repeat, "off");
});

test("set-volume clamps and rejects junk", () => {
  let state = reduce(frozen(), { type: "set-volume", volume: 150 });
  assert.equal(state.volume, 100);
  state = reduce(state, { type: "set-volume", volume: -3 });
  assert.equal(state.volume, 0);
  const same = frozen();
  assert.equal(reduce(same, { type: "set-volume", volume: "loud" }), same);
  assert.equal(reduce(same, { type: "set-volume" }), same);
});

test("toggle-like adds then removes", () => {
  let state = reduce(frozen(), { type: "toggle-like", trackId: "t7" });
  assert.ok(state.liked.includes("t7"));
  state = reduce(state, { type: "toggle-like", trackId: "t7" });
  assert.ok(!state.liked.includes("t7"));
  // seeded like comes off
  const s2 = reduce(frozen(), { type: "toggle-like", trackId: "t2" });
  assert.ok(!s2.liked.includes("t2"));
  const same = frozen();
  assert.equal(reduce(same, { type: "toggle-like", trackId: "ghost" }), same);
});

test("add-to-queue appends", () => {
  const state = reduce(frozen(), { type: "add-to-queue", trackId: "t30" });
  assert.deepEqual(state.queue, ["t5", "t11", "t22", "t30"]);
});

test("add-to-playlist appends and refuses duplicates", () => {
  let state = reduce(frozen(), { type: "add-to-playlist", playlistId: "p2", trackId: "t30" });
  assert.deepEqual(
    state.playlists.find((p) => p.id === "p2").trackIds,
    ["t5", "t6", "t13", "t14", "t22", "t28", "t30"],
  );
  const same = frozen();
  assert.equal(reduce(same, { type: "add-to-playlist", playlistId: "p1", trackId: "t1" }), same);
  assert.equal(reduce(same, { type: "add-to-playlist", playlistId: "ghost", trackId: "t1" }), same);
});

test("remove-from-playlist removes only from that playlist", () => {
  const state = reduce(frozen(), {
    type: "remove-from-playlist",
    playlistId: "p1",
    trackId: "t1",
  });
  assert.deepEqual(
    state.playlists.find((p) => p.id === "p1").trackIds,
    ["t2", "t9", "t17", "t21", "t24", "t27", "t30"],
  );
  assert.ok(state.playlists.find((p) => p.id === "p3").trackIds.includes("t2"));
  const same = frozen();
  assert.equal(
    reduce(same, { type: "remove-from-playlist", playlistId: "p2", trackId: "t1" }),
    same,
  );
});

test("create-playlist adds a playlist with a fresh id", () => {
  let state = reduce(frozen(), { type: "create-playlist", name: "  Test List  " });
  assert.equal(state.playlists.length, 6);
  const created = state.playlists[5];
  assert.equal(created.name, "Test List");
  assert.equal(created.id, "p6");
  assert.deepEqual(created.trackIds, []);
  state = reduce(state, { type: "create-playlist", name: "Second" });
  assert.equal(state.playlists[6].id, "p7");
  const same = frozen();
  assert.equal(reduce(same, { type: "create-playlist", name: "   " }), same);
  assert.equal(reduce(same, { type: "create-playlist" }), same);
});

test("unknown actions and junk input return the state unchanged", () => {
  const state = frozen();
  for (const action of [
    { type: "nope" },
    null,
    undefined,
    42,
    "play",
    [],
    {},
    { type: 5 },
    { type: "play-track", trackId: "ghost" },
    { type: "add-to-queue" },
    { type: "toggle-like", trackId: "ghost" },
  ]) {
    assert.equal(reduce(state, action), state, `unchanged for ${JSON.stringify(action)}`);
  }
  assert.deepEqual(state.log, []);
});

test("reduce never mutates a deep-frozen state", () => {
  const state = deepFreeze(
    initialState({ nowPlaying: { trackId: "t5", playing: true } }),
  );
  const before = JSON.parse(JSON.stringify(view(state)));
  const actions = [
    { type: "play-track", trackId: "t1" },
    { type: "toggle-play" },
    { type: "next-track" },
    { type: "previous-track" },
    { type: "toggle-shuffle" },
    { type: "cycle-repeat" },
    { type: "set-volume", volume: 10 },
    { type: "toggle-like", trackId: "t7" },
    { type: "add-to-queue", trackId: "t30" },
    { type: "add-to-playlist", playlistId: "p2", trackId: "t30" },
    { type: "remove-from-playlist", playlistId: "p1", trackId: "t1" },
    { type: "create-playlist", name: "Test List" },
  ];
  for (const action of actions) {
    const next = reduce(state, action);
    assert.notEqual(next, state, "known action builds a new state");
    assert.deepEqual(state, { ...state, log: [] }, "original untouched");
  }
  assert.deepEqual(view(state), before);
});

test("view leaves out the log", () => {
  const state = reduce(initialState({}), { type: "toggle-shuffle" });
  const v = view(state);
  assert.ok(!("log" in v));
  assert.deepEqual(Object.keys(v).sort(), [
    "barsShown",
    "lateBar",
    "layout",
    "liked",
    "nowPlaying",
    "playlists",
    "queue",
    "repeat",
    "shuffle",
    "slow",
    "slowMenu",
    "surprise",
    "tracks",
    "volume",
  ]);
  assert.equal(v.shuffle, true);
  assert.ok(!("log" in v.playlists[0]));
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
  state = reduce(state, { type: "play-track", trackId: "t1" });
  assert.equal(state.surprise, null, "not after one action");
  state = reduce(state, { type: "toggle-like", trackId: "t2" });
  assert.ok(state.surprise, "the notice is up after the second action");
  assert.equal(typeof state.surprise.text, "string");
  assert.ok(state.surprise.text.length > 0);
  state = reduce(state, { type: "dismiss-surprise" });
  assert.equal(state.surprise, null, "dismissal clears it");
  state = reduce(state, { type: "play-track", trackId: "t2" });
  assert.equal(state.surprise, null, "it never comes back");
  // Dismissing without a notice changes nothing, not even by reference.
  assert.equal(reduce(state, { type: "dismiss-surprise" }), state);
});

test("the view carries slow, layout and the surprise notice, and reduce stays pure", () => {
  const seed = initialState({ slow: 400, layout: "alt", surprise: 1 });
  const frozenSeed = JSON.stringify(seed);
  const v0 = view(seed);
  assert.equal(v0.slow, 400);
  assert.equal(v0.layout, "alt");
  assert.equal(v0.surprise, null);
  const state = reduce(seed, { type: "play-track", trackId: "t1" });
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

test("with the option off the state and the rendered page are exactly as before", () => {
  const plain = initialState({});
  const on = initialState({ late_bar: 3 });
  const homeHtml = (s) => renderMain(view(s), { name: "home" }, {});
  assert.equal(homeHtml(on), homeHtml(plain), "the option must not touch the page markup");
  assert.ok(!homeHtml(on).includes("late-bar"), "the bar is page-side, never in the page");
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
  state = reduce(state, { type: "play-track", trackId: "t1" });
  const before = structuredClone(state);
  const after = reduce(state, { type: "late-bar-shown" });
  assert.equal(after.barsShown, before.barsShown + 1);
  assert.equal(after.log.length, before.log.length, "the user action count stays the same");
  delete after.barsShown;
  delete before.barsShown;
  assert.deepEqual(after, before, "no other field changed");
  const frozen = deepFreeze(state);
  reduce(frozen, { type: "late-bar-shown" });
});

test("closing the bar logs a user action and changes nothing else", () => {
  const state = initialState({ late_bar: 3 });
  const after = reduce(state, { type: "close-late-bar" });
  assert.equal(after.log.length, 1);
  assert.equal(after.log[0].type, "close-late-bar");
  assert.equal(after.barsShown, state.barsShown);
  assert.deepEqual(after.nowPlaying, state.nowPlaying);
  assert.deepEqual(after.queue, state.queue);
  // With the option off there is no bar to close, not even a log entry.
  const plain = initialState({});
  assert.equal(reduce(plain, { type: "close-late-bar" }), plain);
});

test("bar appearances do not count for the surprise option", () => {
  let state = initialState({ late_bar: 3, surprise: 2 });
  state = reduce(state, { type: "play-track", trackId: "t1" });
  state = reduce(state, { type: "late-bar-shown" }); // not a user action
  state = reduce(state, { type: "toggle-like", trackId: "t2" }); // the second user action
  assert.ok(state.surprise, "surprise still fires after the second user action");
  assert.equal(state.barsShown, 1);
});

// --- demo option: drop_first (off by default) ----------------------------------------

test("drop_first is off by default and rejects junk values", () => {
  assert.equal(initialState({}).dropFirst, null);
  assert.equal(initialState({ drop_first: 42 }).dropFirst, null);
  assert.equal(initialState({ drop_first: "add-to-playlist" }).dropFirst, "add-to-playlist");
  assert.equal(initialState({ drop_first: "not_an_action" }).dropFirst, null);
  assert.equal(initialState({ drop_first: null }).dropFirst, null);
  assert.equal(initialState({ drop_first: ["toggle-like"] }).dropFirst, null);
});

test("drop_first drops the first add, the second works, no trace on the page", () => {
  const add = { type: "add-to-playlist", playlistId: "p1", trackId: "t20" };
  let state = initialState({ drop_first: "add-to-playlist" });
  const viewBefore = view(state);
  state = reduce(state, add);
  // The playlist did not grow and the view the page renders is identical.
  assert.equal(state.playlists[0].trackIds.includes("t20"), false);
  assert.deepEqual(view(state), viewBefore);
  assert.equal(state.log.length, 1);
  assert.equal(state.log[0].type, "add-to-playlist");
  assert.equal(state.log[0].dropped, 1);
  assert.equal(view(state).log, undefined);
  state = reduce(state, add);
  assert.equal(state.playlists[0].trackIds.includes("t20"), true);
  assert.equal(state.log.length, 2);
  assert.equal(state.log[1].dropped, undefined);
  // Only the first is dropped; a third add works too.
  const add2 = { type: "add-to-playlist", playlistId: "p1", trackId: "t5" };
  state = reduce(state, add2);
  assert.equal(state.playlists[0].trackIds.includes("t5"), true);
});

test("drop_first leaves other action types untouched", () => {
  let state = initialState({ drop_first: "toggle-like" });
  state = reduce(state, { type: "play-track", trackId: "t1" }); // another type works
  assert.equal(state.nowPlaying.trackId, "t1");
  state = reduce(state, { type: "toggle-like", trackId: "t1" }); // first like: dropped
  assert.deepEqual(state.liked, ["t2", "t13"], "no filled heart appeared");
  state = reduce(state, { type: "toggle-shuffle" }); // another type works
  assert.equal(state.shuffle, true);
  state = reduce(state, { type: "toggle-like", trackId: "t1" }); // second like: works
  assert.ok(state.liked.includes("t1"));
});

test("a dropped dismissal still closes the notice it would close", () => {
  // The surprise notice lives in state, so the drop keeps the page looking
  // like a success: the notice closes, the log records the drop.
  let state = initialState({ surprise: 1, drop_first: "dismiss-surprise" });
  state = reduce(state, { type: "play-track", trackId: "t1" }); // arms the notice
  assert.ok(state.surprise);
  state = reduce(state, { type: "dismiss-surprise" });
  assert.equal(state.surprise, null, "the notice closes as after a success");
  assert.equal(state.log[state.log.length - 1].dropped, 1);
});
