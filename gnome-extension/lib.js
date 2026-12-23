// Pure helpers for the Hello Computer GNOME Shell extension.
//
// No gi:// imports in here on purpose: Node loads this file directly so the
// logic can be tested without a shell (see lib.test.mjs).

const MAX_LABEL_CHARS = 40;

// Timing budget for the action ring. The engine waits EngineConfig.settle_ms
// (default 350, crates/agent-types/src/config.rs) after an action before it
// screenshots again, and planner_request only reaches the shell after that, so
// a ring still on screen would be captured. VISIBLE_MS + FADE_MS must stay
// comfortably under settle_ms; lib.test.mjs pins the sum below 300.
export const VISIBLE_MS = 180;
export const FADE_MS = 100;

// Parses one JSON line from the agent socket. Returns the message object, or
// null for blank lines, malformed JSON, and non-object JSON.
export function parseLine(line) {
    if (typeof line !== 'string')
        return null;
    const trimmed = line.trim();
    if (!trimmed)
        return null;
    let msg;
    try {
        msg = JSON.parse(trimmed);
    } catch (e) {
        return null;
    }
    return msg !== null && typeof msg === 'object' ? msg : null;
}

function isTraceEvent(msg, name) {
    return !!msg && msg.type === 'trace' && !!msg.event && msg.event.event === name;
}

export function isActionExec(msg) {
    return isTraceEvent(msg, 'action_exec');
}

export function isPlannerRequest(msg) {
    return isTraceEvent(msg, 'planner_request');
}

// The 0-1 point an action acts on, or null for actions without one
// (type, press and wait have no position).
export function actionPoint(msg) {
    const at = msg?.event?.action?.at;
    if (!at || typeof at.x !== 'number' || typeof at.y !== 'number')
        return null;
    return { x: at.x, y: at.y };
}

// Same rounding as NormPoint::to_pixels in crates/agent-types: NaN becomes 0,
// values clamp into 0..1, then the result lands on the pixel grid.
export function pointToStage(fraction, width, height) {
    return {
        x: toPixel(clampUnit(fraction?.x), width),
        y: toPixel(clampUnit(fraction?.y), height),
    };
}

function clampUnit(value) {
    const v = Number(value);
    if (Number.isNaN(v))
        return 0;
    return Math.min(Math.max(v, 0), 1);
}

function toPixel(fraction, length) {
    const size = Math.max(Math.trunc(Number(length)) || 0, 0);
    const last = Math.max(size - 1, 0);
    return Math.min(Math.floor(fraction * size), last);
}

// The text shown next to the ring. Long target names are cut short so the
// label stays readable.
export function labelFor(target) {
    if (typeof target !== 'string')
        return '';
    const text = target.trim();
    if (text.length <= MAX_LABEL_CHARS)
        return text;
    return `${text.slice(0, MAX_LABEL_CHARS - 1)}…`;
}
