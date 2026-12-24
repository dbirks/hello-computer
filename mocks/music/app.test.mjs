import assert from "node:assert/strict";
import { test } from "node:test";
import { initialState, reduce, view } from "./app.mjs";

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
