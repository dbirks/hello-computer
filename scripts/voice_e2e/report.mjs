#!/usr/bin/env node
// Turns the voice e2e logs into the timing report.
//
// Reads the feed log (clip starts and ends, written by the pw-record shim) and
// the service message log (written by client.mjs), and prints the delays the
// task asks for:
//
//   story a: end of the request speech to the task start;
//   story b: end of the correction speech to the ledger's user update;
//   story c: end of the "stop" word to the run's end, which must be within
//            2 s. The clips carry half a second of silence at each end, so
//            the word ends half a second before the clip does; the deadline
//            is measured from that estimate as well.
//
// usage: report.mjs --story a|b|c --feed FILE --messages FILE

"use strict";

import fs from "node:fs";

function arg(name) {
  const index = process.argv.indexOf(`--${name}`);
  if (index >= 0 && index + 1 < process.argv.length) return process.argv[index + 1];
  console.error(`report: missing --${name}`);
  process.exit(2);
}

const story = arg("story");
const feed = fs
  .readFileSync(arg("feed"), "utf8")
  .split("\n")
  .filter(Boolean)
  .map((line) => JSON.parse(line));
const messages = fs
  .readFileSync(arg("messages"), "utf8")
  .split("\n")
  .filter(Boolean)
  .map((line) => JSON.parse(line));

const TRAILING_SILENCE_MS = 500; // The fixture clips pad half a second at each end.

function clipEnd(name) {
  const entry = feed.find((entry) => entry.event === "clip_end" && entry.file === name);
  if (!entry) {
    console.error(`report: clip ${name} never ended in the feed log`);
    process.exit(2);
  }
  return entry.ts_ms;
}

function findMessage(match) {
  return messages.find((entry) => match(entry.msg));
}

function isTrace(name) {
  return (msg) => msg.type === "trace" && msg.event && msg.event.event === name;
}

let failures = 0;

function report(label, ms) {
  console.log(`${label}: ${ms} ms`);
}

function check(label, ms, limitMs) {
  const ok = ms !== null && ms <= limitMs;
  console.log(`${label}: ${ms === null ? "never arrived" : `${ms} ms`} (limit ${limitMs} ms) ${ok ? "PASS" : "FAIL"}`);
  if (!ok) failures += 1;
}

const runStarted = findMessage(isTrace("run_started"));
if (!runStarted) {
  console.error("report: the run never started");
  process.exit(2);
}

if (story === "a") {
  report("request speech end to task start", runStarted.ts_ms - clipEnd("request.wav"));
} else if (story === "b") {
  report("request speech end to task start", runStarted.ts_ms - clipEnd("request.wav"));
  // The first user update is the run's own setup line; the correction's
  // update is the one that arrives after the correction clip was spoken.
  const correctionEnd = clipEnd("correction.wav");
  const userUpdate = messages.find(
    (entry) => entry.ts_ms >= correctionEnd && isTrace("user_update")(entry.msg),
  );
  if (!userUpdate) {
    console.error("report: no user update in the ledger after the correction");
    process.exit(2);
  }
  console.log(`user update text: ${JSON.stringify(userUpdate.msg.event.text)}`);
  report("correction speech end to user update", userUpdate.ts_ms - correctionEnd);
} else if (story === "c") {
  const stopEnd = clipEnd("stop.wav");
  const terminal = findMessage(
    (msg) => msg.type === "status" && msg.status && ["done", "cancelled", "failed", "needs_user"].includes(msg.status.state),
  );
  if (!terminal) {
    console.error("report: the run never reached a terminal status");
    process.exit(2);
  }
  console.log(`terminal status: ${terminal.msg.status.state}`);
  if (terminal.msg.status.state !== "cancelled") {
    console.log("FAIL the run did not end as cancelled");
    failures += 1;
  }
  check("stop clip end to run end", terminal.ts_ms - stopEnd, 2000);
  check("stop word end (clip end - 0.5 s silence) to run end", terminal.ts_ms - (stopEnd - TRAILING_SILENCE_MS), 2000);
  // Nothing is done afterwards: no action and no new run after the terminal
  // status.
  const after = messages.filter(
    (entry) =>
      entry.ts_ms > terminal.ts_ms &&
      ((entry.msg.type === "trace" && ["action_exec", "run_started"].includes(entry.msg.event.event)) ||
        (entry.msg.type === "status" && entry.msg.status.state === "running")),
  );
  if (after.length > 0) {
    console.log(`FAIL ${after.length} event(s) after the run ended`);
    failures += 1;
  } else {
    console.log("nothing done after the run ended: PASS");
  }
}

process.exit(failures === 0 ? 0 : 1);