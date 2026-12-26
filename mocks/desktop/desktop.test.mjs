import assert from "node:assert/strict";
import { test } from "node:test";

import { liveState } from "./desktop-state.mjs";
import { inSandbox, raiseBrowser, resetDesktop, windowIds } from "./desktop.mjs";

test("only the test container counts as the sandbox", () => {
  assert.equal(inSandbox({ HELLO_SANDBOX: "1" }, "/home/agent"), true);
  assert.equal(inSandbox({}, "/home/agent"), false);
  assert.equal(inSandbox({ HELLO_SANDBOX: "1" }, "/home/someone"), false);
});

test("outside the container nothing is deleted and no window is touched", async (t) => {
  if (inSandbox()) return t.skip("runs outside the container only");
  await assert.rejects(resetDesktop(), /only runs in the test container/);
  await assert.rejects(liveState(), /only runs in the test container/);
  assert.deepEqual(windowIds("chromium"), []);
  raiseBrowser();
});
