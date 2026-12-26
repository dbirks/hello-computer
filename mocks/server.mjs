// Serves the mock sites. No dependencies.
//
// The app port is what the agent's browser sees. The control port is for tests only: it exposes
// the full state and can reset it.
import { createServer } from "node:http";
import { readdir, readFile } from "node:fs/promises";
import { extname, join, normalize, sep } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { raiseBrowser } from "./desktop/desktop.mjs";

const ROOT = fileURLToPath(new URL(".", import.meta.url));
const TYPES = {
  ".html": "text/html; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
};

/** Finds every folder with an app.mjs and loads it. */
export async function loadApps(root = ROOT) {
  const apps = new Map();
  for (const entry of await readdir(root, { withFileTypes: true })) {
    if (!entry.isDirectory()) continue;
    const file = join(root, entry.name, "app.mjs");
    const module = await import(pathToFileURL(file)).catch((error) => {
      if (error.code === "ERR_MODULE_NOT_FOUND") return null;
      throw error;
    });
    if (module) apps.set(entry.name, { module, state: module.initialState({}) });
  }
  return apps;
}

function send(res, status, body, type = "application/json; charset=utf-8") {
  res.writeHead(status, { "content-type": type, "cache-control": "no-store" });
  res.end(typeof body === "string" || Buffer.isBuffer(body) ? body : JSON.stringify(body));
}

async function readJson(req) {
  let text = "";
  for await (const chunk of req) text += chunk;
  return text ? JSON.parse(text) : {};
}

async function serveFile(res, root, app, path) {
  const base = join(root, app);
  const file = normalize(join(base, path || "index.html"));
  if (!file.startsWith(base + sep)) return send(res, 403, { error: "forbidden" });
  try {
    send(res, 200, await readFile(file), TYPES[extname(file)] ?? "application/octet-stream");
  } catch {
    send(res, 404, { error: "not found" });
  }
}

function guard(handler) {
  return (req, res) =>
    handler(req, res).catch((error) => send(res, 400, { error: String(error?.message ?? error) }));
}

/** Returns the two servers, not yet listening. */
export function createServers(apps, root = ROOT) {
  const app = createServer(
    guard(async (req, res) => {
      const [, name, ...rest] = decodeURIComponent(new URL(req.url, "http://x").pathname).split("/");
      const entry = apps.get(name);
      if (!entry) return send(res, 404, { error: "no such app" });
      if (rest.length === 0) {
        res.writeHead(302, { location: `/${name}/` });
        return res.end();
      }
      const path = rest.join("/");
      if (path === "api/state") return send(res, 200, entry.module.view(entry.state));
      if (path === "api/action" && req.method === "POST") {
        entry.state = entry.module.reduce(entry.state, await readJson(req));
        return send(res, 200, entry.module.view(entry.state));
      }
      return serveFile(res, root, name, path);
    }),
  );

  const control = createServer(
    guard(async (req, res) => {
      const { pathname } = new URL(req.url, "http://x");
      if (pathname === "/__health") return send(res, 200, { apps: [...apps.keys()] });
      if (pathname.startsWith("/__state/")) {
        const entry = apps.get(pathname.slice("/__state/".length));
        if (!entry) return send(res, 404, { error: "no such app" });
        // Apps with a `live` hook (desktop) are read from the real machine.
        if (typeof entry.module.live === "function") {
          return send(res, 200, await entry.module.live());
        }
        return send(res, 200, entry.state);
      }
      if (pathname === "/__reset" && req.method === "POST") {
        const { app: name, options = {} } = await readJson(req);
        const entry = apps.get(name);
        if (!entry) return send(res, 404, { error: "no such app" });
        if (typeof entry.module.reset === "function") {
          // The desktop reset drives the real programs and raises their
          // window itself; a web reset puts the browser back on top.
          await entry.module.reset(options);
        } else {
          entry.state = entry.module.initialState(options);
          raiseBrowser();
        }
        return send(res, 200, { ok: true });
      }
      return send(res, 404, { error: "not found" });
    }),
  );
  return { app, control };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const appPort = Number(process.env.MOCK_PORT ?? 8080);
  const controlPort = Number(process.env.MOCK_CONTROL_PORT ?? 8081);
  const servers = createServers(await loadApps());
  servers.app.listen(appPort, "0.0.0.0");
  servers.control.listen(controlPort, "0.0.0.0");
  console.log(`mock sites on :${appPort}, control on :${controlPort}`);
}
