// The live half of the desktop app: read the folder, the trash and the
// Mousepad window titles afresh, so the oracle always sees the real machine.
import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import { readdir, readFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";

import { DOCS, inSandbox, windowIds } from "./desktop.mjs";

const TRASH_FILES = join(homedir(), ".local", "share", "Trash", "files");
const MAX_TEXT_BYTES = 20 * 1024;

function isText(buffer) {
  if (buffer.byteLength > MAX_TEXT_BYTES) return false;
  try {
    new TextDecoder("utf-8", { fatal: true }).decode(buffer);
    return true;
  } catch {
    return false;
  }
}

async function readTree(root, prefix, files, folders) {
  for (const entry of await readdir(root, { withFileTypes: true })) {
    const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
    if (entry.isDirectory()) {
      folders.push(rel);
      await readTree(join(root, entry.name), rel, files, folders);
    } else {
      const buffer = await readFile(join(root, entry.name));
      // Text files carry their content; anything else only its size.
      files[rel] = isText(buffer) ? buffer.toString("utf8") : { size: buffer.byteLength };
    }
  }
}

/** True when any Mousepad window title starts with the unsaved marker. */
function hasUnsavedChanges() {
  return windowIds("mousepad").some((id) => {
    let name = "";
    try {
      name = execFileSync("xdotool", ["getwindowname", id], {
        encoding: "utf8",
        stdio: ["ignore", "pipe", "ignore"],
      }).trim();
    } catch {
      return false;
    }
    return name.startsWith("*") && name.endsWith(" - Mousepad");
  });
}

/** The state the oracle checks, read fresh from disk and from the windows. */
export async function liveState() {
  if (!inSandbox()) throw new Error("the desktop app only runs in the test container");
  const files = {};
  const folders = [];
  if (existsSync(DOCS)) await readTree(DOCS, "", files, folders);
  const trash = existsSync(TRASH_FILES) ? (await readdir(TRASH_FILES)).sort() : [];
  return { files, folders: folders.sort(), trash, unsaved: hasUnsavedChanges() };
}