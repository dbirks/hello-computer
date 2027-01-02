// Module interface of the desktop app for the mock server. The desktop has no
// web page, so the app port serves nothing interesting and `reduce` never runs;
// the control port uses `reset` and `live`, which do the real desktop work.
import { resetDesktop } from "./desktop.mjs";
import { liveState } from "./desktop-state.mjs";

const EMPTY = { files: {}, folders: [], trash: [], unsaved: false };

export function initialState() {
  return structuredClone(EMPTY);
}

// There is no action endpoint a browser could call for this app.
export function reduce(state) {
  return state;
}

export function view(state) {
  return state;
}

export const reset = resetDesktop;
export const live = liveState;
