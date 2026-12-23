// Capture labelled mock-app views through Chromium's DevTools protocol.
// Run inside the sandbox; the VNC helper supplies the full desktop, not just the page viewport.
import { execFile } from "node:child_process";
import { mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

const execFileAsync = promisify(execFile);
const root = dirname(fileURLToPath(import.meta.url));
const output = join(root, "data");
const appOrigin = process.env.GROUNDING_APP_ORIGIN ?? "http://127.0.0.1:8080";
const controlOrigin = process.env.GROUNDING_CONTROL_ORIGIN ?? "http://127.0.0.1:8081";
const debugOrigin = process.env.GROUNDING_DEBUG_ORIGIN ?? "http://127.0.0.1:9222";
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function connect() {
  const pages = await (await fetch(`${debugOrigin}/json/list`)).json();
  const page = pages.find((entry) => entry.type === "page");
  if (!page) throw new Error("Chromium has no page target");
  const ws = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    ws.addEventListener("open", resolve, { once: true });
    ws.addEventListener("error", reject, { once: true });
  });
  let nextId = 0;
  const pending = new Map();
  ws.addEventListener("message", (event) => {
    const message = JSON.parse(event.data);
    if (!message.id || !pending.has(message.id)) return;
    const { resolve, reject } = pending.get(message.id);
    pending.delete(message.id);
    if (message.error) reject(new Error(message.error.message));
    else resolve(message.result);
  });
  ws.addEventListener("close", () => {
    for (const { reject } of pending.values()) reject(new Error("DevTools socket closed"));
    pending.clear();
  });
  const call = (method, params = {}) => new Promise((resolve, reject) => {
    const id = ++nextId;
    pending.set(id, { resolve, reject });
    ws.send(JSON.stringify({ id, method, params }));
  });
  const evaluate = async (expression) => {
    const result = await call("Runtime.evaluate", {
      expression, returnByValue: true, awaitPromise: true,
    });
    if (result.exceptionDetails) throw new Error(result.exceptionDetails.text);
    return result.result.value;
  };
  return { call, evaluate, close: () => ws.close() };
}

async function pointFor(cdp, label) {
  const query = JSON.stringify(label);
  const point = await cdp.evaluate(`(() => {
    const el = [...document.querySelectorAll('[data-label]')].find((node) => node.dataset.label === ${query});
    if (!el) return null;
    let r = el.getBoundingClientRect();
    const visible = r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight;
    if (!visible) {
      el.scrollIntoView({block: 'center', inline: 'center'});
      r = el.getBoundingClientRect();
    }
    return {x: r.left + r.width / 2, y: r.top + r.height / 2, width: r.width, height: r.height};
  })()`);
  if (!point || point.width < 1 || point.height < 1) {
    throw new Error(`step target not found: ${label}`);
  }
  return point;
}

async function doStep(cdp, step) {
  const point = await pointFor(cdp, step.hover ?? step.click);
  await cdp.call("Input.dispatchMouseEvent", { type: "mouseMoved", x: point.x, y: point.y });
  if (step.click) {
    await cdp.call("Input.dispatchMouseEvent", {
      type: "mousePressed", x: point.x, y: point.y, button: "left", clickCount: 1,
    });
    await cdp.call("Input.dispatchMouseEvent", {
      type: "mouseReleased", x: point.x, y: point.y, button: "left", clickCount: 1,
    });
  }
  await sleep(250);
}

async function waitForPage(cdp, url) {
  for (let attempt = 0; attempt < 100; attempt++) {
    const ready = await cdp.evaluate(`!window.__groundingPreviousDocument && location.href === ${JSON.stringify(url)} && document.readyState === 'complete' && document.querySelectorAll('[data-label]').length > 0`);
    if (ready) return;
    await sleep(100);
  }
  throw new Error(`page did not render labelled elements at ${url}`);
}

async function desktopPng() {
  const { stdout } = await execFileAsync(process.execPath, ["/opt/hello/screenshot.mjs"], {
    encoding: "buffer", maxBuffer: 128 * 1024 * 1024,
  });
  if (stdout.length < 24 || stdout.readUInt32BE(0) !== 0x89504e47) {
    throw new Error("full-desktop screenshot is not a PNG");
  }
  return stdout;
}

async function collect(cdp) {
  return cdp.evaluate(`(() => {
    const offset = {
      x: window.screenX + (window.outerWidth - window.innerWidth) / 2,
      y: window.screenY + window.outerHeight - window.innerHeight,
    };
    const rows = [];
    for (const el of document.querySelectorAll('[data-label]')) {
      const r = el.getBoundingClientRect();
      const cx = r.left + r.width / 2;
      const cy = r.top + r.height / 2;
      if (r.width < 12 || r.height < 12) continue;
      if (r.left < -1 || r.top < -1 || r.right > innerWidth + 1 || r.bottom > innerHeight + 1) continue;
      if (cx < 0 || cy < 0 || cx >= innerWidth || cy >= innerHeight) continue;
      const style = getComputedStyle(el);
      if (style.display === 'none' || style.visibility === 'hidden' || Number(style.opacity) === 0) continue;
      if (el.checkVisibility && !el.checkVisibility({checkOpacity: true, checkVisibilityCSS: true})) continue;
      const hit = document.elementFromPoint(cx, cy);
      if (!hit || (hit !== el && !el.contains(hit))) continue;
      rows.push({label: el.dataset.label, left: r.left, top: r.top, right: r.right, bottom: r.bottom});
    }
    return {offset, screenWidth: screen.width, screenHeight: screen.height, rows};
  })()`);
}

function pngSize(png) {
  return { width: png.readUInt32BE(16), height: png.readUInt32BE(20) };
}

async function main() {
  const views = JSON.parse(await readFile(join(root, "views.json"), "utf8"));
  if (views.length < 24) throw new Error("at least 24 views are required");
  await rm(output, { recursive: true, force: true });
  await mkdir(output, { recursive: true });
  const targets = [];
  const cdp = await connect();
  try {
    await cdp.call("Page.enable");
    for (const [index, view] of views.entries()) {
      if (!/^[a-z0-9][a-z0-9-]*$/.test(view.name)) throw new Error(`unsafe view name: ${view.name}`);
      const reset = await fetch(`${controlOrigin}/__reset`, {
        method: "POST", headers: { "content-type": "application/json" },
        body: JSON.stringify({ app: view.app, options: view.options ?? {} }),
      });
      if (!reset.ok) throw new Error(`reset failed for ${view.name}: ${reset.status}`);
      const hash = view.hash ?? "";
      const url = `${appOrigin}/${view.app}/?grounding=${index}${hash.startsWith("#") ? hash : `#${hash}`}`;
      await cdp.evaluate("window.__groundingPreviousDocument = true");
      await cdp.call("Page.navigate", { url });
      await waitForPage(cdp, url);
      await sleep(700);
      for (const step of view.steps ?? []) await doStep(cdp, step);
      await sleep(view.app === "news" ? 2600 : view.options?.slowMenu ? 1500 : 1200);
      // VNC can return the previous compositor frame just after a popup opens.
      await desktopPng();
      await sleep(400);
      const png = await desktopPng();
      const geometry = await collect(cdp);
      const size = pngSize(png);
      if (size.width < 1 || size.height < 1 || geometry.screenWidth < 1 || geometry.screenHeight < 1) {
        throw new Error(`invalid screen geometry for ${view.name}`);
      }
      await writeFile(join(output, `${view.name}.png`), png);
      for (const row of geometry.rows) {
        const box = [
          (geometry.offset.x + row.left) / geometry.screenWidth,
          (geometry.offset.y + row.top) / geometry.screenHeight,
          (geometry.offset.x + row.right) / geometry.screenWidth,
          (geometry.offset.y + row.bottom) / geometry.screenHeight,
        ];
        if (box.some((value) => !Number.isFinite(value) || value < 0 || value > 1)) continue;
        targets.push({ image: `${view.name}.png`, app: view.app, label: row.label, box });
      }
      console.log(`${view.name}: ${geometry.rows.length} targets, ${size.width}x${size.height}`);
    }
  } finally {
    cdp.close();
  }
  await writeFile(join(output, "targets.jsonl"), targets.map((target) => JSON.stringify(target)).join("\n") + "\n");
  console.log(`wrote ${targets.length} targets from ${views.length} views`);
}

main().catch((error) => {
  console.error(error instanceof Error ? error.message : String(error));
  process.exitCode = 1;
});
