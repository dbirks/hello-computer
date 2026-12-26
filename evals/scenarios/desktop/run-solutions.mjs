// Plays the desktop solutions in a fresh sandbox container and judges them.
// Run inside the container (it needs xdotool and the mock control port):
//   node /opt/hello/desktop-solutions/run-solutions.mjs
// For every scenario it resets the desktop app, checks that the untouched
// start state FAILS the checks, resets again, plays the xdotool steps from
// solutions.mjs and checks that all checks then pass. Exit code 1 on any miss.
// HELLO_ONLY=id,id runs a subset; HELLO_DEBUG=1 prints the state after a step.
import { readFileSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { checkPasses, parseToml, resolvePointer } from "./desktop-checks.mjs";
import { reset, state, step } from "./desktop-steps.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));
const SOLUTIONS = (await import(pathToFileURL(join(HERE, "solutions.mjs")).href)).default;

const failures = [];
const only = (process.env.HELLO_ONLY ?? "").split(",").filter(Boolean);
const debug = Boolean(process.env.HELLO_DEBUG);
for (const file of readdirSync(HERE).filter((name) => name.endsWith(".toml")).sort()) {
  const scenario = parseToml(readFileSync(join(HERE, file), "utf8"));
  if (only.length > 0 && !only.includes(scenario.id)) continue;
  const solution = SOLUTIONS[scenario.id];
  if (!solution) {
    failures.push(`${scenario.id}: no solution`);
    continue;
  }
  const current = {
    dir: ".",
    enter(name) {
      this.dir = name;
    },
    goUp() {
      this.dir = ".";
    },
  };
  try {
    await reset();
    const start = await state();
    const startFailing = scenario.checks.filter((check) => !checkPasses(start, check));
    if (startFailing.length === 0) failures.push(`${scenario.id}: start state passes`);

    await reset();
    current.dir = ".";
    for (const act of solution) {
      await step(act, current);
      if (debug) {
        console.log(
          `  after ${JSON.stringify(act)}: dir=${current.dir} ${JSON.stringify(await state())}`,
        );
      }
    }
    const end = await state();
    const failed = scenario.checks.filter((check) => !checkPasses(end, check));
    if (failed.length > 0) {
      for (const check of failed) {
        console.log(
          `  actual for ${check.pointer}: ${JSON.stringify(resolvePointer(end, check.pointer))}`,
        );
      }
      failures.push(`${scenario.id}: ${failed.map((c) => JSON.stringify(c)).join("; ")}`);
    } else {
      console.log(`${scenario.id}: start fails, solution passes`);
    }
  } catch (error) {
    failures.push(`${scenario.id}: ${error.message}`);
  }
}
if (failures.length > 0) {
  for (const failure of failures) console.error(`FAIL ${failure}`);
  process.exitCode = 1;
}