// The reset half of the desktop app: no web pages, just two real programs
// (Mousepad, PCManFM) over one folder. reset() does the real work: stop the
// programs this module started, empty and refill /home/agent/Documents, drop
// the saved settings of both programs, start PCManFM in the folder and wait
// until its window shows. The live state is read in desktop-state.mjs.
import { execFileSync, spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { mkdir, readdir, rm, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { basename, join, resolve, sep } from "node:path";

const HOME = homedir();
export const DOCS = join(HOME, "Documents");
const TRASH_FILES = join(HOME, ".local", "share", "Trash", "files");
const TRASH_INFO = join(HOME, ".local", "share", "Trash", "info");
const CONFIG = join(HOME, ".config");

// The starting folder. Every scenario begins here; names with spaces on
// purpose, because real people write file names with spaces.
export const SEEDS = {
  "meeting notes.txt":
    "Meeting notes - December\nAttendees: Priya, Dana, Sam\nCall the printer company on 555-0148",
  "office contacts.txt":
    "Office contacts\nPrinter company: 555-0192\nFront desk: 555-0110",
  "electricity bill.txt": "Electricity bill\nDecember: 84 kWh\nTotal: 31.20",
  "water bill.txt": "Water bill\nDecember: 9 cubic meters\nTotal: 27.40",
  "todo list.txt": "Todo\n- fix the bike light\n- water the plants",
  "diary.txt": "Diary\nQuiet week, no visitors.",
  "plans.txt": "Plans\nLibrary tour on March 14",
  "ideas.txt": "Ideas\nA blog about old cameras",
  "quotes.txt":
    "Quotes\nThe sea changes its mind every hour.\nKeep a spare key where you can reach it.",
  "daily notes.txt": "Daily notes\n- check the mail",
  "draft one.txt": "Draft one\nOld and unused.",
  "draft two.txt": "Draft two\nAlso old.",
  "draft three.txt": "Draft three\nStill useful.",
};

// The pid of every pcmanfm this module started. Mousepad is launched by
// pcmanfm, so it joins pcmanfm's process group; killing the group stops both.
// Pids are only ever checked against /proc before being signalled, so a
// recycled pid can never be killed by mistake.
let startedPids = [];

/**
 * True only inside our test container. This module deletes files in the home
 * folder and moves windows, so on a normal computer it must do nothing at all:
 * there, `Documents` and the desktop belong to a person.
 */
export function inSandbox(env = process.env, home = HOME) {
  return env.HELLO_SANDBOX === "1" && home === "/home/agent";
}

/** Resolves `target` and refuses anything outside `root` (which it returns). */
function inside(root, target) {
  const full = resolve(target);
  if (full !== root && !full.startsWith(root + sep)) {
    throw new Error(`refusing to touch ${target}: outside ${root}`);
  }
  return full;
}

function xdotool(args) {
  if (!inSandbox()) throw new Error("the desktop app only runs in the test container");
  // stderr ignored: a window dying mid-query makes xdotool print X errors it
  // cannot avoid; the exit code still says whether it worked.
  return execFileSync("xdotool", args, {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "ignore"],
  }).trim();
}

/** Window ids of a program's class, biggest first; empty when xdotool fails. */
export function windowIds(className) {
  let ids = [];
  try {
    ids = xdotool(["search", "--class", className]).split("\n").filter(Boolean);
  } catch {
    return [];
  }
  return ids
    .map((id) => {
      let area = 0;
      try {
        const text = xdotool(["getwindowgeometry", id]);
        const size = /Geometry: (\d+)x(\d+)/.exec(text);
        area = size ? Number(size[1]) * Number(size[2]) : 0;
      } catch {
        area = 0;
      }
      return { id, area };
    })
    .sort((a, b) => b.area - a.area)
    .map((entry) => entry.id);
}

/** Raises and focuses the biggest window of `className`; false when absent. */
function focusWindow(className) {
  const [id] = windowIds(className);
  if (!id) return false;
  // Openbox runs with raiseOnFocus=no, so activating alone would leave the
  // window behind the ones mapped later; raise it first.
  xdotool(["windowraise", id]);
  xdotool(["windowactivate", id]);
  return true;
}

/** Best effort: put the browser window on top again before a web task. */
export function raiseBrowser() {
  try {
    focusWindow("chromium");
  } catch {
    // No X display (unit tests): nothing to raise, nothing to report.
  }
}

function procExists(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return error.code === "EPERM";
  }
}

/** True when /proc says pid really is one of the two programs we start. */
function isOurProgram(pid) {
  try {
    const cmdline = readFileSync(`/proc/${pid}/cmdline`, "utf8");
    const name = basename(cmdline.split("\0")[0]);
    return name === "pcmanfm" || name === "mousepad";
  } catch {
    return false;
  }
}

function groupLeader(pid) {
  try {
    const stat = readFileSync(`/proc/${pid}/stat`, "utf8");
    // Field 5 of /proc/pid/stat is the process group id; the name may
    // contain spaces, so take the text after the last ") ".
    return Number(stat.slice(stat.lastIndexOf(")") + 2).split(" ")[3]);
  } catch {
    return -1;
  }
}

function signal(pid, signalName) {
  try {
    if (groupLeader(pid) === pid) process.kill(-pid, signalName);
    else process.kill(pid, signalName);
  } catch {
    // Already gone; that is the goal.
  }
}

/** Stops every program this module started, by saved pid only. */
async function stopStarted() {
  const pids = startedPids;
  startedPids = [];
  for (const pid of pids) {
    if (!isOurProgram(pid)) continue;
    signal(pid, "SIGTERM");
    for (let waited = 0; waited < 40 && procExists(pid); waited += 1) {
      await new Promise((done) => setTimeout(done, 50));
    }
    if (procExists(pid)) signal(pid, "SIGKILL");
  }
}

async function wipe(root) {
  for (const entry of await readdir(root, { withFileTypes: true })) {
    await rm(inside(root, join(root, entry.name)), {
      recursive: true,
      force: true,
    });
  }
}

/** The real reset: equal folder, equal settings, one window on top. */
export async function resetDesktop() {
  if (!inSandbox()) throw new Error("the desktop app only runs in the test container");
  await stopStarted();

  await mkdir(DOCS, { recursive: true });
  await wipe(DOCS);
  for (const [name, text] of Object.entries(SEEDS)) {
    await writeFile(inside(DOCS, join(DOCS, name)), text, "utf8");
  }

  await mkdir(TRASH_FILES, { recursive: true });
  await mkdir(TRASH_INFO, { recursive: true });
  await wipe(TRASH_FILES);
  await wipe(TRASH_INFO);

  for (const dir of ["mousepad", "pcmanfm"]) {
    await rm(inside(CONFIG, join(CONFIG, dir)), { recursive: true, force: true });
  }
  // Mousepad is the default for text files, so a double-click opens it.
  await writeFile(
    inside(CONFIG, join(CONFIG, "mimeapps.list")),
    "[Default Applications]\ntext/plain=org.xfce.mousepad.desktop\n",
    "utf8",
  );

  const child = spawn("pcmanfm", [DOCS], { detached: true, stdio: "ignore" });
  startedPids.push(child.pid);
  child.unref();

  // Answer only when the window of THIS pcmanfm is there, so the first
  // screenshot of a run already shows the file manager. A dying window from
  // the previous run must not count: its pid is gone, so getwindowpid says no.
  for (let waited = 0; waited < 100; waited += 1) {
    for (const id of windowIds("pcmanfm")) {
      let pid = -1;
      try {
        pid = Number(xdotool(["getwindowpid", id]));
      } catch {
        pid = -1;
      }
      if (pid === child.pid) {
        xdotool(["windowactivate", id]);
        return;
      }
    }
    await new Promise((done) => setTimeout(done, 100));
  }
  throw new Error("pcmanfm window did not appear within 10 s");
}

