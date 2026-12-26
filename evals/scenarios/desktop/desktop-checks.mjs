// Check evaluation and the small TOML subset the desktop scenarios use,
// mirroring crates/bench/src/ops.rs and the scenario schema so the container
// judge and the bench oracle agree. Only run-solutions.mjs uses this.

export function resolvePointer(root, pointer) {
  let current = root;
  for (const raw of pointer.slice(1).split("/")) {
    const token = raw.replaceAll("~1", "/").replaceAll("~0", "~");
    if (current === null || typeof current !== "object") return undefined;
    current = Array.isArray(current) ? current[Number(token)] : current[token];
    if (current === undefined) return undefined;
  }
  return current;
}

function containsValue(value, expected) {
  if (typeof value === "string") {
    return value.toLowerCase().includes(String(expected).toLowerCase());
  }
  if (Array.isArray(value)) return value.some((item) => equalsValue(item, expected));
  return false;
}

export function equalsValue(actual, expected) {
  if (typeof actual === "string" && typeof expected === "string") {
    return actual.toLowerCase() === expected.toLowerCase();
  }
  if (Array.isArray(actual) && Array.isArray(expected)) {
    return (
      actual.length === expected.length &&
      actual.every((item, index) => equalsValue(item, expected[index]))
    );
  }
  return actual === expected;
}

export function checkPasses(state, check) {
  const actual = resolvePointer(state, check.pointer);
  switch (check.op) {
    case "absent":
      return actual === undefined;
    case "exists":
      return actual !== undefined;
    case "not_contains":
      return actual === undefined || !containsValue(actual, check.value);
    case "contains":
      return actual !== undefined && containsValue(actual, check.value);
    case "equals":
      return actual !== undefined && equalsValue(actual, check.value);
    case "length": {
      // Mirrors ops.rs: string chars, array items, object keys.
      const length =
        typeof actual === "string"
          ? [...actual].length
          : Array.isArray(actual)
            ? actual.length
            : actual !== null && typeof actual === "object"
              ? Object.keys(actual).length
              : null;
      return length !== null && length === check.value;
    }
    default:
      throw new Error(`unknown op ${check.op}`);
  }
}

// --- the subset of TOML the scenario files use ------------------------------------

function stripComment(line) {
  let quoted = false;
  for (let i = 0; i < line.length; i += 1) {
    const c = line[i];
    if (quoted) {
      if (c === "\\") i += 1;
      else if (c === '"') quoted = false;
    } else if (c === '"') quoted = true;
    else if (c === "#" && (i === 0 || line[i - 1] === " ")) return line.slice(0, i);
  }
  return line;
}

function parseString(text) {
  let out = "";
  for (let i = 1; i < text.length - 1; i += 1) {
    const c = text[i];
    if (c === "\\") {
      const next = text[i + 1];
      out += next === "n" ? "\n" : next === "t" ? "\t" : next;
      i += 1;
    } else out += c;
  }
  return out;
}

function parseValue(text) {
  if (text.startsWith('"')) return parseString(text);
  if (text === "true") return true;
  if (text === "false") return false;
  if (text === "{}") return {};
  if (text.startsWith("[")) {
    return text
      .slice(1, -1)
      .split(",")
      .map((item) => item.trim())
      .filter(Boolean)
      .map(parseValue);
  }
  return Number(text);
}

export function parseToml(text) {
  const root = {};
  let current = root;
  for (const raw of text.split("\n")) {
    const line = stripComment(raw).trim();
    if (!line) continue;
    if (line.startsWith("[[")) {
      const name = line.slice(2, -2).trim();
      if (!Array.isArray(root[name])) root[name] = [];
      current = {};
      root[name].push(current);
      continue;
    }
    const eq = line.indexOf("=");
    current[line.slice(0, eq).trim()] = parseValue(line.slice(eq + 1).trim());
  }
  return root;
}