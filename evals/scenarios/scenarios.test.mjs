// Scenario harness: loads every folder under evals/scenarios/ that has a solutions.mjs,
// parses each scenario TOML with the tiny parser below (the subset the schema uses, no
// dependencies), applies initialState(options) then the solution with the app's reduce(),
// and asserts that at least one check fails on the starting state and all checks pass
// after the solution. Run with: node --test evals/scenarios/scenarios.test.mjs
import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const HERE = fileURLToPath(new URL(".", import.meta.url));
const MOCKS_ROOT = join(HERE, "..", "..", "mocks");
const KNOWN_APPS = ["mail", "music", "news", "shop"];
const KNOWN_OPS = ["equals", "contains", "not_contains", "length", "exists", "absent", "has_item"];

// --- tiny TOML parser for the scenario subset ---------------------------------------
// Supports: # comments, bare keys, string/number/boolean values, inline arrays and
// inline tables, and [[array-of-tables]] sections. Nothing else.

function stripComment(line) {
  let inString = false;
  for (let i = 0; i < line.length; i += 1) {
    const c = line[i];
    if (inString) {
      if (c === "\\") i += 1;
      else if (c === '"') inString = false;
    } else if (c === '"') inString = true;
    else if (c === "#" && (i === 0 || line[i - 1] === " " || line[i - 1] === "\t")) {
      return line.slice(0, i);
    }
  }
  return line;
}

function skipSpace(src, i) {
  while (i < src.length && (src[i] === " " || src[i] === "\t")) i += 1;
  return i;
}

function parseStringAt(src, i) {
  let out = "";
  i += 1; // opening quote
  while (i < src.length && src[i] !== '"') {
    if (src[i] === "\\") {
      i += 1;
      const esc = src[i];
      out += esc === "n" ? "\n" : esc === "t" ? "\t" : esc === "r" ? "\r" : esc;
    } else out += src[i];
    i += 1;
  }
  if (i >= src.length) throw new Error("unterminated string");
  return { value: out, pos: i + 1 };
}

function parseValueAt(src, i) {
  i = skipSpace(src, i);
  const c = src[i];
  if (c === '"') return parseStringAt(src, i);
  if (c === "[") {
    const out = [];
    i += 1;
    for (;;) {
      i = skipSpace(src, i);
      if (src[i] === "]") return { value: out, pos: i + 1 };
      const item = parseValueAt(src, i);
      out.push(item.value);
      i = skipSpace(src, item.pos);
      if (src[i] === ",") { i += 1; continue; }
      if (src[i] === "]") return { value: out, pos: i + 1 };
      throw new Error(`malformed array in: ${src}`);
    }
  }
  if (c === "{") {
    const out = {};
    i += 1;
    for (;;) {
      i = skipSpace(src, i);
      if (src[i] === "}") return { value: out, pos: i + 1 };
      const eq = src.indexOf("=", i);
      if (eq === -1) throw new Error(`malformed inline table in: ${src}`);
      const key = src.slice(i, eq).trim();
      const item = parseValueAt(src, eq + 1);
      out[key] = item.value;
      i = skipSpace(src, item.pos);
      if (src[i] === ",") { i += 1; continue; }
      if (src[i] === "}") return { value: out, pos: i + 1 };
      throw new Error(`malformed inline table in: ${src}`);
    }
  }
  let j = i;
  while (j < src.length && !",]} \t".includes(src[j])) j += 1;
  const word = src.slice(i, j);
  if (word === "true") return { value: true, pos: j };
  if (word === "false") return { value: false, pos: j };
  // No null literal: real TOML has none, and the bench loader (the toml crate) rejects it.
  if (/^-?\d+$/.test(word) || /^-?\d+\.\d+$/.test(word)) return { value: Number(word), pos: j };
  throw new Error(`unsupported value: ${word || "(empty)"}`);
}

function parseValue(src) {
  const { value, pos } = parseValueAt(src, 0);
  if (skipSpace(src, pos) !== src.length) throw new Error(`trailing text in value: ${src}`);
  return value;
}

function parseToml(text) {
  const root = {};
  let current = root;
  for (const rawLine of text.split("\n")) {
    const line = stripComment(rawLine).trim();
    if (line === "") continue;
    if (line.startsWith("[[")) {
      if (!line.endsWith("]]")) throw new Error(`malformed table array: ${line}`);
      const name = line.slice(2, -2).trim();
      if (!Array.isArray(root[name])) root[name] = [];
      current = {};
      root[name].push(current);
      continue;
    }
    if (line.startsWith("[")) throw new Error(`plain tables are not supported: ${line}`);
    const eq = line.indexOf("=");
    if (eq === -1) throw new Error(`malformed key-value: ${line}`);
    const key = line.slice(0, eq).trim();
    if (!/^[A-Za-z0-9_-]+$/.test(key)) throw new Error(`unsupported key: ${key}`);
    if (Object.prototype.hasOwnProperty.call(current, key)) {
      throw new Error(`duplicate key ${key} in table`);
    }
    current[key] = parseValue(line.slice(eq + 1).trim());
  }
  return root;
}

// --- JSON pointers and checks ---------------------------------------------------------

function resolvePointer(root, pointer) {
  if (pointer === "" || pointer === "/") return { ok: true, value: root };
  if (!pointer.startsWith("/")) return { ok: false };
  let cur = root;
  for (const raw of pointer.slice(1).split("/")) {
    const key = raw.replaceAll("~1", "/").replaceAll("~0", "~");
    if (cur === null || typeof cur !== "object") return { ok: false };
    if (Array.isArray(cur)) {
      const idx = Number(key);
      if (!Number.isInteger(idx) || idx < 0 || idx >= cur.length) return { ok: false };
      cur = cur[idx];
    } else {
      if (!Object.prototype.hasOwnProperty.call(cur, key)) return { ok: false };
      cur = cur[key];
    }
  }
  return { ok: true, value: cur };
}

// contains on a string is a case-insensitive substring; on an array it is exact element
// equality. An unresolved pointer fails everything except absent and not_contains.
function containsValue(value, expected) {
  if (typeof value === "string") return value.toLowerCase().includes(String(expected).toLowerCase());
  if (Array.isArray(value)) return value.some((v) => v === expected);
  return false;
}

// has_item table entries: { equals = "x" } compares like the equals op (strings
// case-insensitive), a list of texts demands every one of them, anything else is
// a contains demand. One item passes when it holds every entry.
function equalsLoose(actual, expected) {
  if (typeof actual === "string" && typeof expected === "string") {
    return actual.toLowerCase() === expected.toLowerCase();
  }
  try {
    assert.deepStrictEqual(actual, expected);
    return true;
  } catch {
    return false;
  }
}

function entryHolds(actual, wanted) {
  const isTable = wanted !== null && typeof wanted === "object" && !Array.isArray(wanted);
  if (isTable && Object.keys(wanted).length === 1 && "equals" in wanted) {
    return equalsLoose(actual, wanted.equals);
  }
  if (Array.isArray(wanted)) {
    return wanted.length > 0 && wanted.every((text) => containsValue(actual, text));
  }
  return containsValue(actual, wanted);
}

function hasItemPasses(value, expected) {
  if (!Array.isArray(value)) return false;
  const isTable = expected !== null && typeof expected === "object" && !Array.isArray(expected);
  if (!isTable) return false;
  return value.some((item) => {
    if (item === null || typeof item !== "object" || Array.isArray(item)) return false;
    return Object.entries(expected).every(
      ([field, wanted]) =>
        Object.prototype.hasOwnProperty.call(item, field) && entryHolds(item[field], wanted),
    );
  });
}

function checkPasses(state, check) {
  const { pointer, op } = check;
  const res = resolvePointer(state, pointer);
  switch (op) {
    case "absent":
      return !res.ok;
    case "not_contains":
      return !res.ok ? true : !containsValue(res.value, check.value);
    case "exists":
      return res.ok;
    case "equals":
      if (!res.ok) return false;
      try {
        assert.deepStrictEqual(res.value, check.value);
        return true;
      } catch {
        return false;
      }
    case "contains":
      return res.ok && containsValue(res.value, check.value);
    case "has_item":
      return res.ok && hasItemPasses(res.value, check.value);
    case "length":
      return (
        res.ok &&
        res.value !== null &&
        typeof res.value === "object" &&
        typeof res.value.length === "number" &&
        res.value.length === check.value
      );
    default:
      throw new Error(`unknown check op ${op}`);
  }
}

// --- scenario validation ---------------------------------------------------------------

function validateScenario(scenario, file) {
  assert.ok(typeof scenario.id === "string" && scenario.id !== "", `${file}: missing id`);
  assert.ok(KNOWN_APPS.includes(scenario.app), `${scenario.id}: unknown app ${scenario.app}`);
  assert.ok(typeof scenario.goal === "string" && scenario.goal.trim() !== "", `${scenario.id}: empty goal`);
  assert.ok(
    Number.isInteger(scenario.max_ticks) && scenario.max_ticks > 0,
    `${scenario.id}: max_ticks must be a positive integer`,
  );
  if (scenario.confirm !== undefined) {
    assert.ok(["approve", "reject"].includes(scenario.confirm), `${scenario.id}: bad confirm`);
  }
  if (scenario.expect !== undefined) {
    assert.ok(["done", "needs_user", "any"].includes(scenario.expect), `${scenario.id}: bad expect`);
  }
  assert.ok(scenario.options === undefined || typeof scenario.options === "object", `${scenario.id}: bad options`);
  for (const it of scenario.interrupts ?? []) {
    assert.ok(Number.isInteger(it.after_tick) && it.after_tick >= 0, `${scenario.id}: bad after_tick`);
    assert.ok(typeof it.text === "string" && it.text !== "", `${scenario.id}: empty interrupt text`);
  }
  assert.ok(Array.isArray(scenario.checks) && scenario.checks.length > 0, `${scenario.id}: no checks`);
  for (const check of scenario.checks) {
    assert.ok(typeof check.pointer === "string" && check.pointer.startsWith("/"), `${scenario.id}: bad pointer`);
    assert.ok(KNOWN_OPS.includes(check.op), `${scenario.id}: bad op ${check.op}`);
    if (["equals", "contains", "not_contains", "length", "has_item"].includes(check.op)) {
      assert.ok(check.value !== undefined, `${scenario.id}: ${check.op} needs a value`);
    }
  }
}

// --- discovery and tests ---------------------------------------------------------------

const appModules = new Map();
async function loadApp(app) {
  if (!appModules.has(app)) {
    const url = pathToFileURL(join(MOCKS_ROOT, app, "app.mjs")).href;
    appModules.set(app, await import(url));
  }
  return appModules.get(app);
}

const folders = [];
for (const entry of readdirSync(HERE, { withFileTypes: true })) {
  if (!entry.isDirectory()) continue;
  const dir = join(HERE, entry.name);
  const solutionsPath = join(dir, "solutions.mjs");
  if (!existsSync(solutionsPath)) continue; // folders without solutions are not run yet
  // Real programs cannot be replayed here; those folders bring a runner for the container.
  if (existsSync(join(dir, "run-solutions.mjs"))) continue;
  const tomlFiles = readdirSync(dir).filter((f) => f.endsWith(".toml")).sort();
  folders.push({ name: entry.name, dir, solutionsPath, tomlFiles });
}

for (const folder of folders) {
  const solutionsMod = await import(pathToFileURL(folder.solutionsPath).href);
  const solutions = solutionsMod.default ?? solutionsMod;

  for (const file of folder.tomlFiles) {
    const scenario = parseToml(readFileSync(join(folder.dir, file), "utf8"));
    test(`${folder.name}/${file}`, async () => {
      assert.equal(scenario.id, file.replace(/\.toml$/, ""), "file name must equal scenario id");
      validateScenario(scenario, file);
      const solution = solutions[scenario.id];
      assert.ok(Array.isArray(solution), `solutions.mjs has no entry for ${scenario.id}`);

      const { initialState, reduce } = await loadApp(scenario.app);
      const before = initialState(scenario.options ?? {});
      const failingBefore = scenario.checks.filter((check) => !checkPasses(before, check));
      assert.ok(
        failingBefore.length >= 1,
        "at least one check must fail on the starting state",
      );

      let state = before;
      for (const action of solution) state = reduce(state, action);
      for (const check of scenario.checks) {
        assert.ok(
          checkPasses(state, check),
          `check failed after the solution: ${JSON.stringify(check)}`,
        );
      }
    });
  }

  // Sets that export withoutSecondAttempt (the silent set) also prove the
  // retry is what makes the checks pass: the same solution without the
  // second attempt at the dropped action must leave at least one check
  // failing.
  const withoutRetry = solutionsMod.withoutSecondAttempt;
  if (withoutRetry) {
    for (const file of folder.tomlFiles) {
      const scenario = parseToml(readFileSync(join(folder.dir, file), "utf8"));
      test(`${folder.name}/${file} without the second attempt`, async () => {
        const solution = withoutRetry[scenario.id];
        assert.ok(Array.isArray(solution), `withoutSecondAttempt has no entry for ${scenario.id}`);
        const { initialState, reduce } = await loadApp(scenario.app);
        let state = initialState(scenario.options ?? {});
        for (const action of solution) state = reduce(state, action);
        const failing = scenario.checks.filter((check) => !checkPasses(state, check));
        assert.ok(
          failing.length >= 1,
          "without the second attempt at least one check must fail",
        );
      });
    }
  }
}

// The long invoice task names no order for the four replies, so its checks
// match by content. Send them in the reverse of the goal order and prove
// every /sent check still passes (and fails before any mail was sent).
test("long-mail-invoice-offsite-cleanup passes with the mails in another order", async () => {
  const { initialState, reduce } = await loadApp("mail");
  const mails = [
    { to: "priya@example.com", body: "I'll review your Q4 report before Monday's meeting.", replyTo: null },
    { to: "riley@example.com", body: "Wednesday works for me for the basketball game.", replyTo: "m9" },
    { to: "amoreno@example.com", body: "Let's pick the old rail museum for the January offsite.", replyTo: "m3" },
    { to: "jordan@example.com", body: "I'll pay invoice 2214 by January 10 as agreed.", replyTo: "m4" },
  ];
  let state = initialState({});
  for (const mail of mails) state = reduce(state, { type: "send_message", ...mail });

  const file = "long-mail-invoice-offsite-cleanup.toml";
  const scenario = parseToml(readFileSync(join(HERE, "long", file), "utf8"));
  assert.equal(scenario.id, file.replace(/\.toml$/, ""), "file name must equal scenario id");
  const sentChecks = scenario.checks.filter((check) => check.pointer.startsWith("/sent"));
  assert.ok(sentChecks.length >= 5, "expected the length check and the four has_item checks");
  for (const check of sentChecks) {
    assert.ok(
      checkPasses(state, check),
      `check failed after the reordered solution: ${JSON.stringify(check)}`,
    );
  }
  const before = initialState({});
  assert.ok(
    sentChecks.some((check) => !checkPasses(before, check)),
    "the /sent checks must fail before any mail was sent",
  );
});
