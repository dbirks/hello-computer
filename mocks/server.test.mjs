import assert from "node:assert/strict";
import { once } from "node:events";
import { after, before, test } from "node:test";
import { createServers } from "./server.mjs";

const counter = {
  initialState: ({ start = 0 }) => ({ n: start, secret: "answer", log: [] }),
  reduce: (s, a) => (a.type === "add" ? { ...s, n: s.n + a.by, log: [...s.log, a] } : s),
  view: ({ n }) => ({ n }),
};
let servers, app, control;

before(async () => {
  const apps = new Map([["counter", { module: counter, state: counter.initialState({}) }]]);
  servers = createServers(apps);
  for (const s of Object.values(servers)) await once(s.listen(0, "127.0.0.1"), "listening");
  app = `http://127.0.0.1:${servers.app.address().port}`;
  control = `http://127.0.0.1:${servers.control.address().port}`;
});
after(() => Object.values(servers).forEach((s) => s.close()));

const post = (url, body) => fetch(url, { method: "POST", body: JSON.stringify(body) });

test("actions change state, and only the control port shows all of it", async () => {
  const view = await (await post(`${app}/counter/api/action`, { type: "add", by: 2 })).json();
  assert.deepEqual(view, { n: 2 });
  assert.equal((await (await fetch(`${control}/__state/counter`)).json()).secret, "answer");
  assert.equal((await fetch(`${app}/__state/counter`)).status, 404);
});

test("reset takes options", async () => {
  await post(`${control}/__reset`, { app: "counter", options: { start: 9 } });
  assert.equal((await (await fetch(`${app}/counter/api/state`)).json()).n, 9);
});

test("apps with reset and live hooks drive themselves", async () => {
  const calls = [];
  let reads = 0;
  const fake = {
    initialState: () => ({ stale: true }),
    reduce: (state) => state,
    view: (state) => state,
    reset: async (options) => {
      calls.push(options);
    },
    live: async () => ({ reads: (reads += 1), fresh: true }),
  };
  const local = createServers(new Map([["desk", { module: fake, state: fake.initialState() }]]));
  for (const server of Object.values(local)) await once(server.listen(0, "127.0.0.1"), "listening");
  const base = `http://127.0.0.1:${local.control.address().port}`;
  try {
    await post(`${base}/__reset`, { app: "desk", options: { seed: 3 } });
    assert.deepEqual(calls, [{ seed: 3 }]);
    // The stored state stays stale: the hook re-reads the machine instead.
    assert.equal((await (await fetch(`${base}/__state/desk`)).json()).stale, undefined);
    const first = await (await fetch(`${base}/__state/desk`)).json();
    const second = await (await fetch(`${base}/__state/desk`)).json();
    assert.equal(first.fresh, true);
    assert.ok(second.reads > first.reads, "live is called per read");
  } finally {
    for (const server of Object.values(local)) server.close();
  }
});

test("a failing reset hook answers with an error", async () => {
  const broken = {
    initialState: () => ({}),
    reduce: (state) => state,
    view: (state) => state,
    reset: async () => {
      throw new Error("window did not appear");
    },
  };
  const local = createServers(new Map([["bad", { module: broken, state: {} }]]));
  for (const server of Object.values(local)) await once(server.listen(0, "127.0.0.1"), "listening");
  try {
    const res = await post(`http://127.0.0.1:${local.control.address().port}/__reset`, {
      app: "bad",
    });
    assert.equal(res.status, 400);
  } finally {
    for (const server of Object.values(local)) server.close();
  }
});

test("bad input is an error, not a crash", async () => {
  const res = await fetch(`${app}/counter/api/action`, { method: "POST", body: "{nope" });
  assert.equal(res.status, 400);
  assert.equal((await fetch(`${app}/counter/..%2f..%2fserver.mjs`)).status, 403);
});
