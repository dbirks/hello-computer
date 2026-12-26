// The xdotool engine of the desktop solutions: window helpers, the icon grid
// of a maximized PCManFM window and one step interpreter. run-solutions.mjs
// drives a scenario with `step`, `reset` and `state`.
import { execFileSync } from "node:child_process";

const CONTROL = process.env.HELLO_CONTROL ?? "http://127.0.0.1:8081";

// Icon grid of a maximized 1280x800 PCManFM window, measured once:
// first icon centre at (205,118), 94.4 px per column, 81 px per row, 11 per row.
const GRID = { x0: 205, dx: 94.4, y0: 118, dy: 81, cols: 11 };

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

function xdotool(args) {
  // stderr ignored: a window dying mid-query makes xdotool print X errors it
  // cannot avoid; the exit code still says whether it worked.
  return execFileSync("xdotool", args, {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "ignore"],
  }).trim();
}

function safe(fn) {
  try {
    return fn();
  } catch {
    return "";
  }
}

function windowIds(className) {
  const ids = safe(() => xdotool(["search", "--class", className]))
    .split("\n")
    .filter(Boolean);
  return ids
    .map((id) => {
      const size = /Geometry: (\d+)x(\d+)/.exec(safe(() => xdotool(["getwindowgeometry", id])));
      return { id, area: size ? Number(size[1]) * Number(size[2]) : 0 };
    })
    .sort((a, b) => b.area - a.area)
    .map((entry) => entry.id);
}

function focus(className) {
  // A window may still be mapping right after a reset; retry a little.
  for (let attempt = 0; attempt < 50; attempt += 1) {
    const [id] = windowIds(className);
    if (id) {
      xdotool(["windowraise", id]);
      xdotool(["windowactivate", id]);
      return;
    }
    execFileSync("sleep", ["0.1"]); // synchronous pause inside a sync loop
  }
  throw new Error(`no ${className} window`);
}

function waitDialog(fragment, timeoutMs = 6000) {
  for (let waited = 0; waited < timeoutMs; waited += 100) {
    // xdotool search exits non-zero while no window matches yet.
    const [id] = safe(() => xdotool(["search", "--name", fragment]))
      .split("\n")
      .filter(Boolean);
    if (id) {
      xdotool(["windowactivate", "--sync", id]);
      return id;
    }
    sleep(100);
  }
  throw new Error(`dialog "${fragment}" did not appear`);
}

function click(x, y, times = 1) {
  xdotool(["mousemove", String(Math.round(x)), String(Math.round(y))]);
  xdotool(["click", "--repeat", String(times), "--delay", "0.15", "1"]);
}

const parentOf = (key) => {
  const cut = key.lastIndexOf("/");
  return cut === -1 ? "." : key.slice(0, cut);
};

function entriesOf(state, dir) {
  const folders = state.folders.filter((folder) => parentOf(folder) === dir).sort();
  const files = Object.keys(state.files)
    .filter((file) => parentOf(file) === dir)
    .sort();
  return [...folders, ...files];
}

function itemPoint(state, dir, name) {
  const entries = entriesOf(state, dir);
  const index = entries.indexOf(name);
  if (index === -1) throw new Error(`${name} is not in ${dir} (${entries.join(", ")})`);
  return {
    x: GRID.x0 + (index % GRID.cols) * GRID.dx,
    y: GRID.y0 + Math.floor(index / GRID.cols) * GRID.dy,
  };
}

export async function reset() {
  const response = await fetch(`${CONTROL}/__reset`, {
    method: "POST",
    body: JSON.stringify({ app: "desktop" }),
  });
  if (!response.ok) throw new Error(`reset failed: ${await response.text()}`);
}

export async function state() {
  const response = await fetch(`${CONTROL}/__state/desktop`);
  if (!response.ok) throw new Error(`state failed: ${await response.text()}`);
  return response.json();
}

// One xdotool step. `dir` is the folder PCManFM currently shows; the steps
// move it, so the runner follows along instead of guessing coordinates.
export async function step(act, current) {
  const dir = current.dir;
  switch (act.act) {
    case "open_item": {
      focus("pcmanfm");
      const point = itemPoint(await state(), dir, act.name);
      click(point.x, point.y, 2);
      await sleep(900);
      break;
    }
    case "select_item": {
      focus("pcmanfm");
      const point = itemPoint(await state(), dir, act.name);
      click(point.x, point.y);
      await sleep(250);
      break;
    }
    case "key":
      xdotool(["key", "--clearmodifiers", act.keys]);
      await sleep(250);
      break;
    case "type":
      xdotool(["type", "--clearmodifiers", "--delay", "20", act.text]);
      await sleep(200);
      break;
    case "wait":
      await sleep(act.ms);
      break;
    case "back":
      focus("pcmanfm");
      xdotool(["key", "--clearmodifiers", "BackSpace"]);
      await sleep(400);
      current.goUp();
      break;
    case "new_folder":
      focus("pcmanfm");
      xdotool(["key", "--clearmodifiers", "ctrl+shift+n"]);
      waitDialog("Creating New Folder");
      xdotool(["key", "--clearmodifiers", "ctrl+a"]);
      xdotool(["type", "--clearmodifiers", act.name]);
      xdotool(["key", "--clearmodifiers", "Return"]);
      await sleep(400);
      break;
    case "rename":
      focus("pcmanfm");
      click(...Object.values(itemPoint(await state(), dir, act.from)));
      await sleep(250);
      xdotool(["key", "--clearmodifiers", "F2"]);
      waitDialog("Rename");
      xdotool(["key", "--clearmodifiers", "ctrl+a"]);
      xdotool(["type", "--clearmodifiers", act.to]);
      xdotool(["key", "--clearmodifiers", "Return"]);
      await sleep(400);
      break;
    case "trash":
      focus("pcmanfm");
      click(...Object.values(itemPoint(await state(), dir, act.name)));
      await sleep(250);
      xdotool(["key", "--clearmodifiers", "Delete"]);
      waitDialog("Confirm");
      xdotool(["key", "--clearmodifiers", "Return"]);
      await sleep(500);
      break;
    case "move": {
      focus("pcmanfm");
      click(...Object.values(itemPoint(await state(), dir, act.name)));
      await sleep(250);
      xdotool(["key", "--clearmodifiers", "ctrl+x"]);
      await sleep(250);
      if (act.into !== dir) {
        const point = itemPoint(await state(), dir, act.into);
        click(point.x, point.y, 2);
        await sleep(500);
        current.enter(act.into);
      }
      xdotool(["key", "--clearmodifiers", "ctrl+v"]);
      await sleep(400);
      break;
    }
    case "save":
      focus("mousepad");
      xdotool(["key", "--clearmodifiers", "ctrl+s"]);
      await sleep(700);
      break;
    case "save_as":
      focus("mousepad");
      xdotool(["key", "--clearmodifiers", "ctrl+shift+s"]);
      waitDialog("Save As");
      xdotool(["key", "--clearmodifiers", "slash"]);
      await sleep(300);
      xdotool(["type", "--clearmodifiers", `home/agent/Documents/${act.name}`]);
      await sleep(200);
      click(GRID.x0 + 1023, 777); // the Save button of a maximized dialog
      await sleep(900);
      break;
    default:
      throw new Error(`unknown step ${JSON.stringify(act)}`);
  }
}