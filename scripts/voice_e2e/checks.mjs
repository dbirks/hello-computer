#!/usr/bin/env node
// Evaluates voice e2e story checks against a mock site's state, the same way
// `bench oracle` does (crates/bench/src/ops.rs): RFC 6901 pointers, the ops
// equals / contains / not_contains / length / exists / absent, case-insensitive
// string comparison.
//
// usage: checks.mjs --state FILE --checks FILE
//
// The checks file is {"checks": [{"pointer": "...", "op": "...", "value": ...}]}.
// Exits 0 when every check passes, 1 otherwise.

"use strict";

import fs from "node:fs";

function arg(name) {
  const index = process.argv.indexOf(`--${name}`);
  if (index >= 0 && index + 1 < process.argv.length) return process.argv[index + 1];
  console.error(`checks: missing --${name}`);
  process.exit(2);
}

const state = JSON.parse(fs.readFileSync(arg("state"), "utf8"));
const { checks } = JSON.parse(fs.readFileSync(arg("checks"), "utf8"));

// Resolves an RFC 6901 pointer; missing pieces resolve to undefined.
function resolve(pointer) {
  if (!pointer.startsWith("/")) return undefined;
  let current = state;
  for (const raw of pointer.slice(1).split("/")) {
    const token = raw.replaceAll("~1", "/").replaceAll("~0", "~");
    if (current === null || typeof current !== "object") return undefined;
    if (Array.isArray(current)) {
      const index = Number(token);
      if (!Number.isInteger(index) || index < 0 || index >= current.length) return undefined;
      current = current[index];
    } else {
      if (!Object.prototype.hasOwnProperty.call(current, token)) return undefined;
      current = current[token];
    }
  }
  return current;
}

// String comparison is case-insensitive; arrays and objects compare
// element by element, exactly as the bench oracle does.
function equals(actual, expected) {
  if (expected === undefined) return false;
  if (typeof actual === "string" && typeof expected === "string") {
    return actual.toLowerCase() === expected.toLowerCase();
  }
  if (Array.isArray(actual) && Array.isArray(expected)) {
    return actual.length === expected.length && actual.every((a, i) => equals(a, expected[i]));
  }
  if (actual !== null && typeof actual === "object" && expected !== null && typeof expected === "object") {
    const keys = Object.keys(actual);
    return (
      keys.length === Object.keys(expected).length &&
      keys.every((key) =>
        Object.prototype.hasOwnProperty.call(expected, key) && equals(actual[key], expected[key]),
      )
    );
  }
  return actual === expected;
}

function contains(actual, expected) {
  if (expected === undefined) return false;
  if (typeof actual === "string") {
    return typeof expected === "string" && actual.toLowerCase().includes(expected.toLowerCase());
  }
  if (Array.isArray(actual)) {
    if (Array.isArray(expected)) return expected.every((e) => actual.some((a) => equals(a, e)));
    return actual.some((a) => equals(a, expected));
  }
  return false;
}

function hasLength(actual, expected) {
  if (expected === undefined) return false;
  let length;
  if (typeof actual === "string") length = [...actual].length;
  else if (Array.isArray(actual) || (actual !== null && typeof actual === "object")) {
    length = Object.keys(actual).length;
  } else return false;
  return length === Number(expected);
}

let passed = 0;
let failed = 0;
for (const check of checks) {
  const actual = resolve(check.pointer);
  const missing = actual === undefined;
  let ok;
  switch (check.op) {
    case "absent":
      ok = missing;
      break;
    case "exists":
      ok = !missing;
      break;
    case "not_contains":
      ok = missing || !contains(actual, check.value);
      break;
    case "equals":
      ok = equals(actual, check.value);
      break;
    case "contains":
      ok = contains(actual, check.value);
      break;
    case "length":
      ok = hasLength(actual, check.value);
      break;
    default:
      ok = false;
  }
  if (ok) {
    passed += 1;
  } else {
    failed += 1;
    const shown = missing ? "<missing>" : JSON.stringify(actual);
    console.log(`FAIL ${check.pointer} ${check.op} expected ${JSON.stringify(check.value)}, actual ${shown}`);
  }
}
console.log(failed === 0 ? `OK all ${passed} checks pass` : `FAILED ${failed} of ${passed + failed} checks failed`);
process.exit(failed === 0 ? 0 : 1);