#!/usr/bin/env node
// The test client for `agent serve` in the voice e2e test.
//
// Connects to the service's Unix socket, turns the microphone on, records
// every service message it receives with a timestamp, answers confirmation
// requests the way bench's simulated user does ("approve"), and touches a
// trigger file in the feed directory once the run is far enough along for the
// story's next spoken clip:
//
//   story b: after the third action of the run, so the correction lands
//            while the task is still going;
//   story c: after the second action, so "stop" lands mid-run too.
//
// Exits 0 when the run reaches a terminal status (after a short grace period
// that records anything arriving afterwards), 1 on timeout or a dead service.
// The message log is one JSON object per line: {"ts_ms": ..., "msg": ...}.

"use strict";

import fs from "node:fs";
import net from "node:net";

function arg(name, fallback) {
  const index = process.argv.indexOf(`--${name}`);
  if (index >= 0 && index + 1 < process.argv.length) return process.argv[index + 1];
  return fallback;
}

const socketPath = arg("socket");
const outPath = arg("out");
const story = arg("story");
const triggerDir = arg("triggers");
const timeoutSecs = Number(arg("timeout", "300"));
const graceMs = Number(arg("grace", "4000"));
// Trigger policy: the clip the story speaks mid-run ("correction" or
// "stop"), how many actions the run must have taken, and how long it must
// have been running, before that clip is spoken. Without --trigger the story
// has no second clip and the client never touches a trigger file.
const triggerName = arg("trigger");
const triggerActions = Number(arg("trigger-actions", story === "c" ? "2" : "3"));
const triggerMinMs = Number(arg("trigger-min-ms", story === "c" ? "5000" : "8000"));

if (!socketPath || !outPath || !story) {
  console.error("usage: client.mjs --socket PATH --out FILE --story a|b|c [--triggers DIR]");
  process.exit(2);
}

const out = fs.createWriteStream(outPath);
let actions = 0;
let startedAt = null;
let triggered = false;
let terminalAt = null;
let terminalName = null;
let confirmed = 0;
let micOn = false;

function record(msg) {
  out.write(JSON.stringify({ ts_ms: Date.now(), msg }) + "\n");
}

function note(text) {
  console.error(`client: ${text}`);
}

function send(obj) {
  socket.write(JSON.stringify(obj) + "\n");
}

function touchTrigger(name) {
  if (triggered) return;
  triggered = true;
  fs.mkdirSync(triggerDir, { recursive: true });
  fs.writeFileSync(`${triggerDir}/${name}`, String(Date.now()));
  note(`touched trigger ${name}`);
}

function handleMessage(line) {
  let msg;
  try {
    msg = JSON.parse(line);
  } catch {
    note(`unparsable service line: ${line.slice(0, 120)}`);
    return;
  }
  record(msg);
  if (msg.type === "state" || msg.type === "microphone") {
    // ServiceState::Microphone serialises untagged to {"type":"microphone"}.
    if (typeof msg.on === "boolean") micOn = msg.on;
    return;
  }
  if (msg.type === "trace" && msg.event) {
    const event = msg.event;
    if (event.event === "run_started" && startedAt === null) {
      startedAt = Date.now();
      note(`run started: ${JSON.stringify(event.goal)}`);
    }
    if (event.event === "action_exec") actions += 1;
    if (event.event === "user_update") note(`user update: ${JSON.stringify(event.text)}`);
    if (event.event === "voice_event") note(`voice intent: ${JSON.stringify(event.intent)}`);
    return;
  }
  if (msg.type === "status" && msg.status) {
    const state = msg.status.state;
    if (state === "awaiting_confirmation") {
      confirmed += 1;
      note(`confirmation asked, approving: ${JSON.stringify(msg.status.question)}`);
      send({ type: "confirm", approved: true });
      return;
    }
    if (["done", "cancelled", "failed", "needs_user"].includes(state) && terminalAt === null) {
      terminalAt = Date.now();
      terminalName = state;
      note(`terminal status: ${state}`);
      setTimeout(() => process.exit(terminalName === "failed" || terminalName === "needs_user" ? 1 : 0), graceMs);
    }
  }
}

let socket = null;
let buffer = "";

function connect() {
  socket = net.connect(socketPath);
  socket.on("connect", () => {
    note("connected; turning the microphone on");
    send({ type: "microphone", on: true });
  });
  socket.on("data", (chunk) => {
    buffer += chunk.toString("utf8");
    let index;
    while ((index = buffer.indexOf("\n")) >= 0) {
      const line = buffer.slice(0, index);
      buffer = buffer.slice(index + 1);
      if (line.trim()) handleMessage(line);
    }
  });
  socket.on("error", (error) => note(`socket error: ${error.message}`));
  socket.on("close", () => {
    if (terminalAt === null) {
      note("the service closed the connection before a terminal status");
      process.exit(1);
    }
  });
}

connect();

// The trigger: spoken while the run is live, once it has done enough actions.
if (triggerName) {
  setInterval(() => {
    if (triggered || terminalAt !== null) return;
    if (actions >= triggerActions && startedAt !== null && Date.now() - startedAt >= triggerMinMs) {
      touchTrigger(triggerName);
    }
  }, 250);
}

// The whole test has a hard limit; a run that never ends fails the story.
setTimeout(() => {
  note(`no terminal status within ${timeoutSecs} s; micOn=${micOn} actions=${actions}`);
  process.exit(1);
}, timeoutSecs * 1000);