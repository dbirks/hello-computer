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

test("bad input is an error, not a crash", async () => {
  const res = await fetch(`${app}/counter/api/action`, { method: "POST", body: "{nope" });
  assert.equal(res.status, 400);
  assert.equal((await fetch(`${app}/counter/..%2f..%2fserver.mjs`)).status, 403);
});
