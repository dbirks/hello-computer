// Phase 4 frontend bundle & contract smoke test.
// Zero-dependency: validates the built ui/dist/ output and source contracts.
// Run: node --test ui/tests/smoke.test.mjs
import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, it } from "node:test";

const uiDir = join(dirname(fileURLToPath(import.meta.url)), "..");
const distDir = join(uiDir, "dist");
const distAssetsDir = join(distDir, "assets");

function read(path) {
  return readFileSync(path, "utf8");
}

const PAGES = [
  {
    name: "pill",
    file: "pill.html",
    testIds: [
      "btn-voice", "mode-dual", "mode-fast", "mode-think", "brain-status",
      "goal-input", "btn-stop", "btn-debug", "btn-confirm", "btn-deny",
    ],
  },
  { name: "overlay", file: "overlay.html", testIds: ["overlay-svg"] },
  {
    name: "debug",
    file: "debug.html",
    testIds: ["tab-telemetry", "tab-settings", "toggle-watch-only"],
  },
];

const TAURI_COMMANDS = [
  "start_task", "update_goal", "set_mode", "pause_task", "resume_task",
  "stop_task", "confirm_decision", "set_watch_only", "toggle_voice_live",
  "toggle_tts", "toggle_debug_window", "resize_pill", "get_runtime_flags",
];

describe("built bundle", () => {
  it("dist HTML pages exist and are non-empty", () => {
    for (const page of PAGES) {
      const path = join(distDir, page.file);
      assert.ok(existsSync(path), `missing built page: ui/dist/${page.file}`);
      assert.ok(statSync(path).size > 0, `empty built page: ui/dist/${page.file}`);
    }
  });

  it("every JS/CSS asset referenced by dist HTML exists on disk", () => {
    const referenced = new Set();
    for (const page of PAGES) {
      const html = read(join(distDir, page.file));
      assert.match(html, /<script[^>]+type="module"/, `${page.file} has no module script`);
      const refs = [...html.matchAll(/(?:src|href)="\/assets\/([^"]+)"/g)].map((m) => m[1]);
      assert.ok(refs.length > 0, `${page.file} references no /assets/ files`);
      for (const ref of refs) {
        referenced.add(ref);
        assert.ok(
          existsSync(join(distAssetsDir, ref)),
          `${page.file} references missing asset: ui/dist/assets/${ref}`,
        );
      }
    }
    assert.ok(referenced.size > 0, "no assets referenced by any dist page");
  });

  it("dist assets directory contains the built JS and CSS chunks", () => {
    assert.ok(existsSync(distAssetsDir), "missing ui/dist/assets/");
    const files = readdirSync(distAssetsDir);
    assert.ok(files.some((f) => f.endsWith(".js")), "no built .js chunk in ui/dist/assets/");
    assert.ok(files.some((f) => f.endsWith(".css")), "no built .css chunk in ui/dist/assets/");
  });
});

describe("data-testid hooks", () => {
  for (const page of PAGES) {
    it(`${page.name} hooks exist in source and built HTML`, () => {
      const source = read(join(uiDir, page.file));
      const built = read(join(distDir, page.file));
      for (const id of page.testIds) {
        const needle = `data-testid="${id}"`;
        assert.ok(source.includes(needle), `ui/${page.file} missing ${needle}`);
        assert.ok(built.includes(needle), `ui/dist/${page.file} missing ${needle}`);
      }
    });
  }
});

function assertTokenContract(label, css) {
  assert.match(css, /--fast\s*:\s*#22c55e/i, `${label}: --fast must be #22C55E`);
  assert.match(css, /--slow\s*:\s*#f59e0b/i, `${label}: --slow must be #F59E0B`);
  assert.match(css, /--takeover\s*:\s*#f43f5e/i, `${label}: --takeover must be #F43F5E`);
  assert.match(css, /--sentinel\s*:\s*#ff00ff/i, `${label}: --sentinel must be #FF00FF`);
  const idx = css.indexOf(".sentinel-mode");
  assert.notEqual(idx, -1, `${label}: missing .sentinel-mode rule`);
  const open = css.indexOf("{", idx);
  const close = css.indexOf("}", open);
  assert.ok(open !== -1 && close !== -1, `${label}: malformed .sentinel-mode rule`);
  assert.match(
    css.slice(open, close),
    /border\s*:\s*4px\s+solid\s+var\(--sentinel\)/i,
    `${label}: .sentinel-mode must use a 4px solid var(--sentinel) border`,
  );
}

describe("design tokens", () => {
  it("ui/src/styles/tokens.css defines the mode/sentinel tokens", () => {
    assertTokenContract("tokens.css", read(join(uiDir, "src/styles/tokens.css")));
  });

  it("built CSS defines the same mode/sentinel tokens", () => {
    const builtCss = readdirSync(distAssetsDir).filter((f) => f.endsWith(".css"));
    assert.ok(builtCss.length > 0, "no built .css chunk to check");
    for (const file of builtCss) {
      assertTokenContract(`ui/dist/assets/${file}`, read(join(distAssetsDir, file)));
    }
  });
});

describe("IPC contract (ui/src/ipc.ts)", () => {
  const ipc = read(join(uiDir, "src/ipc.ts"));

  it("invokes the exact snake_case Tauri commands", () => {
    for (const command of TAURI_COMMANDS) {
      const pattern = new RegExp(
        `invokeCommand(?:<[^>]+>)?\\(\\s*["']${command}["']`,
      );
      assert.match(ipc, pattern, `ipc.ts must invoke "${command}"`);
    }
  });

  it("does not invoke bare pause/resume/stop instead of *_task commands", () => {
    for (const bare of ["pause", "resume", "stop"]) {
      assert.doesNotMatch(
        ipc,
        new RegExp(`invokeCommand(?:<[^>]+>)?\\(\\s*["']${bare}["']`),
        `ipc.ts must not invoke bare "${bare}"`,
      );
    }
  });

  it('listens on "hello-event"', () => {
    assert.match(
      ipc,
      /tauriListen(?:<[^>]+>)?\(\s*["']hello-event["']/,
      'ipc.ts must listen on "hello-event"',
    );
  });
});

describe("overlay contract (ui/src/overlay.ts)", () => {
  it("handles both overlay_action and overlay_clear", () => {
    const overlay = read(join(uiDir, "src/overlay.ts"));
    assert.match(overlay, /ev\.type\s*===\s*["']overlay_action["']/, "missing overlay_action handler");
    assert.match(overlay, /ev\.type\s*===\s*["']overlay_clear["']/, "missing overlay_clear handler");
  });

  it("built overlay JS still contains both event types", () => {
    const builtJs = readdirSync(distAssetsDir).filter((f) => f.startsWith("overlay") && f.endsWith(".js"));
    assert.ok(builtJs.length > 0, "no built overlay-*.js chunk");
    const bundle = builtJs.map((f) => read(join(distAssetsDir, f))).join("\n");
    assert.ok(bundle.includes("overlay_action"), "built overlay JS missing overlay_action");
    assert.ok(bundle.includes("overlay_clear"), "built overlay JS missing overlay_clear");
  });
});