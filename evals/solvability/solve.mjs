// Solvability driver: proves every scenario can be completed with real UI input.
//
// For each scenario this resets the mock app, opens a fresh browser tab, performs
// the solution's steps as real mouse/key/wheel events through Chromium's
// debugging protocol (never page functions, never the state endpoint), then runs
// `bench oracle` on the resulting state. One tick per action: click, type, key,
// scroll or hover. Waits and "wait until visible" steps do not count.
//
// Usage (inside the sandbox):
//   node /opt/hello/solvability/solve.mjs [--scenarios DIR] [--only id,id] [--reveal-holdout]
//
// Holdout secrecy: by default the holdout half prints one aggregate line only.
// --reveal-holdout is for debugging the solutions, never for reports.

import { execFileSync } from "node:child_process";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const HERE = fileURLToPath(new URL(".", import.meta.url));
const CONTROL = "http://127.0.0.1:8081";
const DEBUG = "http://127.0.0.1:9222";
const APP_BASE = "http://localhost:8080";

const args = process.argv.slice(2);
const flag = (name) => args.includes(`--${name}`);
const opt = (name, fallback) => {
  const i = args.indexOf(`--${name}`);
  return i === -1 ? fallback : args[i + 1];
};
const SCENARIOS_DIR = opt("scenarios", join(HERE, "..", "scenarios"));
const ONLY = opt("only", null);
const REVEAL = flag("reveal-holdout");
const BENCH = opt("bench", "bench");
const TRACE = flag("trace");

// --- tiny TOML reader for the scenario fields we need ----------------------

function parseScenario(text) {
  const out = {};
  for (const raw of text.split("\n")) {
    const line = raw.replace(/\s+#.*$/, "").trim();
    if (!line || line.startsWith("[") || line.startsWith("#")) continue;
    const eq = line.indexOf("=");
    if (eq === -1) continue;
    const key = line.slice(0, eq).trim();
    let value = line.slice(eq + 1).trim();
    if (value.startsWith('"')) value = JSON.parse(value);
    else if (value.startsWith("{")) {
      value = Object.fromEntries(
        value
          .slice(1, -1)
          .split(",")
          .filter(Boolean)
          .map((pair) => {
            const [k, v] = pair.split("=").map((s) => s.trim());
            return [k, v === "true" ? true : v === "false" ? false : JSON.parse(v)];
          }),
      );
    } else if (value === "true" || value === "false") value = value === "true";
    else if (/^-?\d+$/.test(value)) value = Number(value);
    out[key] = value;
  }
  return out;
}

function scenarios(dir, root = dir) {
  const found = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) found.push(...scenarios(path, root));
    else if (entry.name.endsWith(".toml")) {
      const rel = path.slice(root.length + 1);
      found.push({ suite: rel.includes("/") ? rel.split("/")[0] : "", file: path, ...parseScenario(readFileSync(path, "utf8")) });
    }
  }
  return found.sort((a, b) => a.id.localeCompare(b.id));
}

// --- Chromium debugging protocol -------------------------------------------

function connect(wsUrl) {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(wsUrl);
    ws.onopen = () => resolve(ws);
    ws.onerror = (error) => reject(error);
  });
}

function makeClient(ws) {
  let nextId = 0;
  const waiting = new Map();
  ws.addEventListener("message", (event) => {
    const message = JSON.parse(event.data);
    if (message.id && waiting.has(message.id)) {
      waiting.get(message.id)(message);
      waiting.delete(message.id);
    }
  });
  return (method, params = {}) =>
    new Promise((resolve, reject) => {
      const id = ++nextId;
      waiting.set(id, (message) =>
        message.error ? reject(new Error(message.error.message)) : resolve(message.result),
      );
      ws.send(JSON.stringify({ id, method, params }));
    });
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// --- the step executor -------------------------------------------------------

class Solver {
  constructor(cdp) {
    this.cdp = cdp;
    this.ticks = 0;
  }

  async evaluate(expression) {
    const result = await this.cdp("Runtime.evaluate", { expression, returnByValue: true });
    if (result.exceptionDetails) throw new Error(result.exceptionDetails.exception?.description ?? "evaluate failed");
    return result.result?.value;
  }

  // Finds a visible element by its exact data-label and returns a point on
  // it. Multi-line inline elements (links inside headings) report one rect
  // per line; the first line's middle is where a person aims, and the middle
  // of the whole bounding box can fall in the gap between lines.
  async find(label, { timeout = 5000 } = {}) {
    const deadline = Date.now() + timeout;
    for (;;) {
      const box = await this.evaluate(`(() => {
        const label = ${JSON.stringify(label)};
        for (const el of document.querySelectorAll("[data-label]")) {
          if (el.getAttribute("data-label") !== label) continue;
          const rects = el.getClientRects();
          const r = rects.length ? rects[0] : el.getBoundingClientRect();
          if (r.width === 0 || r.height === 0) continue;
          const style = getComputedStyle(el);
          if (style.visibility === "hidden" || style.display === "none") continue;
          return [r.x + r.width / 2, r.y + r.height / 2];
        }
        return null;
      })()`);
      if (box) return box;
      if (Date.now() > deadline) throw new Error(`no visible element with data-label "${label}"`);
      await sleep(100);
    }
  }

  // Reports where the element is and whether a person could reach it: inside
  // the viewport and not covered or clipped by a scroll container. Also
  // returns the scrollable box to wheel over, so a clipped dropdown option
  // scrolls its own list instead of the page behind it.
  async locate(label) {
    return this.evaluate(`(() => {
      const label = ${JSON.stringify(label)};
      for (const el of document.querySelectorAll("[data-label]")) {
        if (el.getAttribute("data-label") !== label) continue;
        const rects = el.getClientRects();
        const r = rects.length ? rects[0] : el.getBoundingClientRect();
        if (r.width === 0 || r.height === 0) continue;
        const style = getComputedStyle(el);
        if (style.visibility === "hidden" || style.display === "none") continue;
        const cx = r.x + r.width / 2;
        const cy = r.y + r.height / 2;
        let scroller = null;
        for (let p = el.parentElement; p; p = p.parentElement) {
          const ps = getComputedStyle(p);
          if (/(auto|scroll)/.test(ps.overflowY) && p.scrollHeight > p.clientHeight + 1) { scroller = p; break; }
        }
        const box = scroller ? scroller.getBoundingClientRect() : { x: 0, y: 0, width: innerWidth, height: innerHeight };
        const top = document.elementFromPoint(Math.min(Math.max(cx, 0), innerWidth - 1), Math.min(Math.max(cy, 0), innerHeight - 1));
        return {
          cx, cy,
          reachable: cx >= 0 && cy >= 0 && cx <= innerWidth && cy <= innerHeight && (top === el || el.contains(top)),
          box: [box.x, box.y, box.width, box.height],
        };
      }
      return null;
    })()`);
  }

  // Scrolls with the wheel until the element is reachable. Each wheel burst
  // counts as one tick, like a person's scroll gesture.
  async ensureVisible(label, timeout = 6000) {
    const deadline = Date.now() + timeout;
    for (;;) {
      const here = await this.locate(label);
      if (here?.reachable) return;
      if (Date.now() > deadline) {
        const diag = await this.evaluate(`(() => {
          for (const el of document.querySelectorAll("[data-label]")) {
            if (el.getAttribute("data-label") !== ${JSON.stringify(label)}) continue;
            const r = el.getBoundingClientRect();
            const top = document.elementFromPoint(Math.min(Math.max(r.x + r.width / 2, 0), innerWidth - 1), Math.min(Math.max(r.y + r.height / 2, 0), innerHeight - 1));
            return JSON.stringify({ rect: [Math.round(r.x), Math.round(r.y), Math.round(r.width), Math.round(r.height)], top: top ? top.tagName + ":" + (top.getAttribute("data-label") ?? top.className ?? "") : null, contains: top ? el.contains(top) : false, vw: innerWidth, vh: innerHeight });
          }
          return "missing";
        })()`);
        throw new Error(`could not reach element with data-label "${label}" (${diag})`);
      }
      if (!here) {
        await sleep(100); // not on the page yet; wait for the render
        continue;
      }
      const [bx, by, bw, bh] = here.box;
      const down = here.cy > by + bh / 2;
      this.ticks += 1;
      await this.cdp("Input.dispatchMouseEvent", {
        type: "mouseWheel",
        x: Math.min(Math.max(here.cx, bx + 4), bx + bw - 4),
        y: Math.min(Math.max(here.cy, by + 20), by + bh - 20),
        deltaX: 0,
        deltaY: down ? 300 : -300,
      });
      await sleep(150);
    }
  }

  async click(label) {
    await this.ensureVisible(label);
    const [x, y] = await this.find(label, { timeout: 200 });
    await this.cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
    await sleep(40);
    await this.cdp("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", clickCount: 1 });
    await sleep(40);
    await this.cdp("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button: "left", clickCount: 1 });
    this.ticks += 1;
    await sleep(160); // let the page handle the click (and any re-render)
  }

  async hover(label) {
    await this.ensureVisible(label);
    const [x, y] = await this.find(label, { timeout: 200 });
    await this.cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
    this.ticks += 1;
    await sleep(120);
  }

  // Fills a field the way a person does when replacing what is in it: select
  // all with a triple click, then deliver the text with Input.insertText,
  // the CDP input method for composed text (what keyboard drivers use for
  // text that needs shift or punctuation). Fields that search apps keep
  // their old query in would otherwise get the new text appended. The value
  // is verified afterwards and the fill is retried, because a layout shift
  // (a banner sliding in, a re-render) can steal the click or the focus.
  async type(label, text) {
    for (let attempt = 1; attempt <= 3; attempt += 1) {
      await this.ensureVisible(label);
      const [x, y] = await this.find(label, { timeout: 200 });
      await this.cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
      for (const count of [1, 2, 3]) {
        await this.cdp("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", clickCount: count });
        await this.cdp("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button: "left", clickCount: count });
        await sleep(25);
      }
      await this.cdp("Input.insertText", { text });
      await sleep(120);
      const value = await this.evaluate(`(() => {
        for (const el of document.querySelectorAll("[data-label]")) {
          if (el.getAttribute("data-label") === ${JSON.stringify(label)}) return typeof el.value === "string" ? el.value : null;
        }
        return null;
      })()`);
      if (typeof value === "string" && value.includes(text)) {
        this.ticks += 1;
        await sleep(160);
        return;
      }
      if (attempt === 3) throw new Error(`could not fill "${label}" (value is ${JSON.stringify(value)})`);
      await sleep(200);
    }
  }

  async key(name) {
    const key = { Enter: [13, "Enter", "\r"], Escape: [27, "Escape", ""] }[name];
    if (!key) throw new Error(`unsupported key ${name}`);
    const [code, name2, text] = key;
    await this.cdp("Input.dispatchKeyEvent", { type: "keyDown", key: name2, code: name2, windowsVirtualKeyCode: code, text });
    await this.cdp("Input.dispatchKeyEvent", { type: "keyUp", key: name2, code: name2, windowsVirtualKeyCode: code });
    this.ticks += 1;
    await sleep(160);
  }

  async waitFor(label, timeout = 8000) {
    await this.find(label, { timeout });
  }

  async run(steps) {
    for (const step of steps) {
      if (TRACE) console.log(`  step ${JSON.stringify(step)} (ticks so far ${this.ticks})`);
      if (step.wait) await sleep(step.wait);
      else if (step.waitForLabel) await this.waitFor(step.waitForLabel);
      else if (step.click) await this.click(step.click);
      else if (step.hover) await this.hover(step.hover);
      else if (step.type) await this.type(step.type[0], step.type[1]);
      else if (step.key) await this.key(step.key);
      else throw new Error(`unknown step ${JSON.stringify(step)}`);
      if (TRACE) {
        const after = await this.evaluate(
          `[location.hash, document.activeElement?.getAttribute?.("data-label") ?? null, [...document.querySelectorAll("[data-label]")].length].join(" | ")`,
        );
        console.log(`    after: ${after}`);
      }
    }
  }
}

// --- one scenario -------------------------------------------------------------

async function openTab(app) {
  const created = await fetch(`${DEBUG}/json/new?${APP_BASE}/${app}/`, { method: "PUT" }).then((r) => r.json());
  const tabs = await fetch(`${DEBUG}/json/list`).then((r) => r.json());
  for (const tab of tabs) {
    if ((tab.type === "page" || !tab.type) && tab.id !== created.id) {
      await fetch(`${DEBUG}/json/close/${tab.id}`);
    }
  }
  await fetch(`${DEBUG}/json/activate/${created.id}`);
  return created;
}

async function runScenario(scenario, solution, reveal) {
  const name = `${scenario.suite}/${scenario.id}`;
  const secret = scenario.suite === "holdout" && !reveal;
  try {
    await fetch(`${CONTROL}/__reset`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ app: scenario.app, options: scenario.options ?? {} }),
    });
    const tab = await openTab(scenario.app);
    const ws = await connect(tab.webSocketDebuggerUrl);
    const solver = new Solver(makeClient(ws));
    await solver.evaluate("document.readyState"); // the tab exists; wait for the app
    await sleep(400);
    await solver.run(solution.steps);
    ws.close();
    let passed = true;
    let oracleOutput = "";
    try {
      oracleOutput = execFileSync(BENCH, ["oracle", scenario.id, "--scenarios", SCENARIOS_DIR], { encoding: "utf8" });
    } catch (error) {
      passed = false;
      oracleOutput = error.stdout ?? String(error.message);
    }
    const ok = passed && solver.ticks <= (scenario.max_ticks ?? Infinity);
    if (!secret) {
      console.log(`${ok ? "ok  " : "FAIL"} ${name} ticks=${solver.ticks} max_ticks=${scenario.max_ticks}`);
      for (const line of oracleOutput.trim().split("\n")) if (line.startsWith("FAIL")) console.log(`     ${line}`);
    }
    return { id: scenario.id, suite: scenario.suite, ticks: solver.ticks, max: scenario.max_ticks, ok, secret };
  } catch (error) {
    if (!secret) console.log(`FAIL ${name} steps failed: ${error.message}`);
    return { id: scenario.id, suite: scenario.suite, ticks: null, max: scenario.max_ticks, ok: false, secret, error: error.message };
  }
}

// --- main ---------------------------------------------------------------------

const all = scenarios(SCENARIOS_DIR);
const selected = ONLY ? all.filter((s) => ONLY.split(",").includes(s.id)) : all;
if (selected.length === 0) {
  console.error("no scenarios selected");
  process.exit(2);
}

const results = [];
for (const scenario of selected) {
  const solutionPath = join(HERE, scenario.suite, `${scenario.id}.mjs`);
  let solution;
  try {
    solution = (await import(solutionPath)).default;
  } catch {
    console.log(`FAIL ${scenario.suite}/${scenario.id}: no solution file at ${solutionPath}`);
    results.push({ id: scenario.id, suite: scenario.suite, ticks: null, max: scenario.max_ticks, ok: false, secret: scenario.suite === "holdout" && !REVEAL });
    continue;
  }
  results.push(await runScenario(scenario, solution, REVEAL));
}

const regression = results.filter((r) => r.suite === "regression");
const holdout = results.filter((r) => r.suite === "holdout");
console.log("");
console.log("regression  id                                   ticks  max_ticks  ok");
for (const r of regression) {
  console.log(`${r.ok ? "ok     " : "FAIL   "} ${r.id.padEnd(40)} ${String(r.ticks ?? "-").padStart(5)}  ${String(r.max).padStart(9)}  ${r.ok ? "ok" : "no"}`);
}
const raised = regression.filter((r) => r.ok && r.ticks > 0.7 * r.max);
for (const r of raised) console.log(`note: ${r.id} needs ${r.ticks} ticks; max_ticks should become ${2 * r.ticks}`);
console.log(`regression: ${regression.filter((r) => r.ok).length}/${regression.length} pass`);
if (holdout.length) {
  const solvable = holdout.filter((r) => r.ok).length;
  console.log(`holdout: ${solvable}/${holdout.length} solvable`);
  if (REVEAL) {
    for (const r of holdout) console.log(`${r.ok ? "ok  " : "FAIL"} ${r.id} ticks=${r.ticks} max=${r.max}`);
  }
}
process.exit(results.every((r) => r.ok) ? 0 : 1);