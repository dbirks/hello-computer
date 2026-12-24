#!/usr/bin/env node
// The test client for `agent serve` in the voice e2e test.
//
// Connects to the service's Unix socket, turns the microphone on, records
// every service message it receives with a timestamp, and answers
// confirmation requests:
//
//   stories a and d: approvals go at once, the way bench's simulated user
//                    does ("approve");
//   stories b and c: an approval is held until the story's second spoken
//                    intent has arrived, like a user who answers by
//                    speaking. Giving up after 20 s fails the story with
//                    a clear message: without the second intent the clip
//                    would never land and the uncorrected task would
//                    finish.
//
// The second clip is spoken after the first completed action and at least
// 1 s into the run, so a fast model cannot finish the task before the
// correction or "stop" is heard.
//
// Story d has no mid-run clip: the request runs to the end, then the
// correction is spoken. The client checks the follow-up run: its goal
// must carry the first goal and the correction, the way the product
// promises a correction that arrives just after the end.
//
// The trigger file the feed shim waits for is touched when the story's
// next clip is due:
//
//   story b: after the first action of the run, so the correction lands
//            while the task is still going;
//   story c: after the first action, so "stop" lands mid-run too;
//   story d: when the first run reaches its terminal status.
//
// Exits 0 when the run (story d: the follow-up run) reaches a terminal
// status, after a short grace period that records anything arriving
// afterwards; 1 on timeout, a dead service or a failed check.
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
// Trigger policy: the clip the story speaks after the run started
// ("correction" or "stop"), how many actions the run must have taken, and
// how long it must have been running, before that clip is spoken. Without
// --trigger the story has no second clip and the client never touches a
// trigger file. Story d speaks its clip after the first run ended instead.
const triggerName = arg("trigger");
const triggerActions = Number(arg("trigger-actions", "1"));
const triggerMinMs = Number(arg("trigger-min-ms", "1000"));
// Stories b and c hold an approval until the second spoken intent
// arrives; the hold gives up with a clear failure after this long.
const holdsApprovals = story === "b" || story === "c";
const holdMs = Number(arg("hold-ms", "20000"));
// Story d: the correction clip is due when the first run ends, and the
// follow-up run must start within this long after it.
const followUpStory = story === "d";
const followUpWaitMs = Number(arg("follow-up-wait-ms", "60000"));

if (!socketPath || !outPath || !story) {
  console.error("usage: client.mjs --socket PATH --out FILE --story a|b|c|d [--triggers DIR]");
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
// Story d: how many runs started, the first goal, the correction spoken
// after the first run, and whether the first run already ended.
let runStarts = 0;
let firstGoal = null;
let correctionText = null;
let firstTerminal = false;
// Stories b and c: a held approval and the second spoken intent.
let heldQuestion = null;
let heldAt = 0;
let secondIntentSeen = false;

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

// The held approval of stories b and c: a user answers by speaking, so
// the approval goes only once the second spoken intent has arrived. An
// interrupt means "correct the task and go on": approve. A cancel means
// the run is ending: never approve, so nothing may be sent afterwards.
function onSecondIntent(kind) {
  secondIntentSeen = true;
  if (heldQuestion === null) return;
  heldQuestion = null;
  if (kind === "interrupt") {
    note("the second intent arrived; approving the held confirmation");
    send({ type: "confirm", approved: true });
  } else {
    note("the stop arrived while the confirmation was open; nothing will be sent");
  }
}

function onVoiceIntent(intent) {
  if (!intent) return;
  if (intent.type === "interrupt") {
    // Story d: the correction the follow-up goal must carry.
    if (followUpStory && correctionText === null) correctionText = intent.correction;
    if (holdsApprovals) onSecondIntent("interrupt");
  } else if (intent.type === "delegate") {
    // The voice model calls the correction a new task; after the first run
    // has ended, such a delegate is the correction the goal must carry.
    if (followUpStory && firstTerminal && correctionText === null) {
      correctionText = intent.instruction;
    }
  } else if (intent.type === "cancel" && holdsApprovals) {
    onSecondIntent("cancel");
  }
}

// Story d: the follow-up run's goal must carry the first goal and the
// correction, the way the product promises a correction that arrives just
// after the end, and never nest a goal in a goal.
function checkFollowUpGoal(goal) {
  const problems = [];
  if (firstGoal === null || !goal.includes(firstGoal)) {
    problems.push(`the goal does not contain the first goal ${JSON.stringify(firstGoal)}`);
  }
  if (correctionText === null || !goal.includes(correctionText)) {
    problems.push(`the goal does not contain the correction ${JSON.stringify(correctionText)}`);
  }
  if ((goal.match(/The last task was/g) || []).length > 1) {
    problems.push("the goal nests a goal in a goal");
  }
  if (problems.length > 0) {
    note(`FOLLOW-UP GOAL FAILED: ${problems.join("; ")}; goal: ${JSON.stringify(goal)}`);
    process.exit(1);
  }
  note(`follow-up goal carries the context: ${JSON.stringify(goal)}`);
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
    if (event.event === "run_started") {
      runStarts += 1;
      if (startedAt === null) {
        startedAt = Date.now();
        firstGoal = event.goal;
        note(`run started: ${JSON.stringify(event.goal)}`);
      } else if (followUpStory && runStarts === 2) {
        checkFollowUpGoal(event.goal);
      }
    }
    if (event.event === "action_exec") actions += 1;
    if (event.event === "user_update") note(`user update: ${JSON.stringify(event.text)}`);
    if (event.event === "voice_event") {
      note(`voice intent: ${JSON.stringify(event.intent)}`);
      onVoiceIntent(event.intent);
    }
    return;
  }
  if (msg.type === "status" && msg.status) {
    const state = msg.status.state;
    if (state === "awaiting_confirmation") {
      confirmed += 1;
      if (holdsApprovals && !secondIntentSeen) {
        heldQuestion = msg.status.question;
        heldAt = Date.now();
        note(`confirmation asked; holding the approval until the second spoken intent: ${JSON.stringify(msg.status.question)}`);
        return;
      }
      note(`confirmation asked, approving: ${JSON.stringify(msg.status.question)}`);
      send({ type: "confirm", approved: true });
      return;
    }
    if (["done", "cancelled", "failed", "needs_user"].includes(state)) {
      if (followUpStory && !firstTerminal) {
        // Story d: the first run ended; the correction clip is due now.
        firstTerminal = true;
        note(`first run reached ${state}; the correction clip is due`);
        touchTrigger(triggerName || "correction");
        setTimeout(() => {
          if (runStarts < 2) {
            note(`FAIL: no follow-up run started within ${followUpWaitMs / 1000} s after the first run ended`);
            process.exit(1);
          }
        }, followUpWaitMs);
        return;
      }
      if (terminalAt === null) {
        terminalAt = Date.now();
        terminalName = state;
        note(`terminal status: ${state}`);
        setTimeout(() => process.exit(terminalName === "failed" || terminalName === "needs_user" ? 1 : 0), graceMs);
      }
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

// The trigger for stories b and c: spoken while the run is live, once it
// has done its first action and been running long enough.
if (triggerName && !followUpStory) {
  setInterval(() => {
    if (triggered || terminalAt !== null) return;
    if (actions >= triggerActions && startedAt !== null && Date.now() - startedAt >= triggerMinMs) {
      touchTrigger(triggerName);
    }
  }, 250);
}

// Stories b and c: a held approval that never sees the second intent
// fails the story clearly instead of hanging.
if (holdsApprovals) {
  setInterval(() => {
    if (heldQuestion === null || secondIntentSeen) return;
    if (Date.now() - heldAt >= holdMs) {
      note(`FAIL: a confirmation was open for ${holdMs / 1000} s but the second spoken intent never arrived; the story's second clip cannot land against it`);
      process.exit(1);
    }
  }, 500);
}

// The whole test has a hard limit; a run that never ends fails the story.
setTimeout(() => {
  note(`no terminal status within ${timeoutSecs} s; micOn=${micOn} actions=${actions} runs=${runStarts}`);
  process.exit(1);
}, timeoutSecs * 1000);
