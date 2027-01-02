import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen } from "@tauri-apps/api/event";
import {
  DEFAULT_RUNTIME_FLAGS,
  type AppEvent,
  type RuntimeFlags,
  type SkyCuaMode,
} from "./types";

export function isTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

type EventHandler = (event: AppEvent) => void;
const browserHandlers = new Set<EventHandler>();

function logBrowserInvoke(command: string, args?: Record<string, unknown>): void {
  const log = ((window as unknown as { __HELLO_INVOKE_LOG__?: Array<{ command: string; args?: unknown }> }).__HELLO_INVOKE_LOG__ ?? []);
  log.push({ command, args });
  (window as unknown as { __HELLO_INVOKE_LOG__: unknown }).__HELLO_INVOKE_LOG__ = log;
}

/** Invoke a Tauri command; in browser preview, records the call and resolves. */
export async function invokeCommand<T>(
  command: string,
  args?: Record<string, unknown>,
): Promise<T> {
  if (!isTauri()) {
    logBrowserInvoke(command, args);
    if (command === "get_runtime_flags") return { ...DEFAULT_RUNTIME_FLAGS } as T;
    return undefined as T;
  }
  return tauriInvoke<T>(command, args);
}

/** Subscribe to `hello-event` broadcasts. Returns an unsubscribe function. */
export function onHelloEvent(handler: EventHandler): () => void {
  if (!isTauri()) {
    browserHandlers.add(handler);
    const win = window as unknown as { __HELLO_DISPATCH_EVENT__?: (ev: AppEvent) => void };
    if (!win.__HELLO_DISPATCH_EVENT__) {
      win.__HELLO_DISPATCH_EVENT__ = (ev: AppEvent) => {
        for (const h of [...browserHandlers]) h(ev);
      };
    }
    return () => {
      browserHandlers.delete(handler);
    };
  }
  let unlisten: (() => void) | undefined;
  void tauriListen<AppEvent>("hello-event", (e) => handler(e.payload)).then((fn) => {
    unlisten = fn;
  });
  return () => unlisten?.();
}

export function startTask(goal: string, mode?: SkyCuaMode): Promise<void> {
  return invokeCommand<void>("start_task", { goal, mode: mode ?? null });
}
export function updateGoal(goal: string): Promise<void> {
  return invokeCommand<void>("update_goal", { goal });
}
export function setMode(mode: SkyCuaMode): Promise<void> {
  return invokeCommand<void>("set_mode", { mode });
}
export function pauseTask(): Promise<void> {
  return invokeCommand<void>("pause_task");
}
export function resumeTask(): Promise<void> {
  return invokeCommand<void>("resume_task");
}
export function stopTask(): Promise<void> {
  return invokeCommand<void>("stop_task");
}
export function confirmDecision(approved: boolean): Promise<void> {
  return invokeCommand<void>("confirm_decision", { approved });
}
export function setWatchOnly(enabled: boolean): Promise<void> {
  return invokeCommand<void>("set_watch_only", { enabled });
}
export function toggleVoiceLive(enabled: boolean): Promise<void> {
  return invokeCommand<void>("toggle_voice_live", { enabled });
}
export function toggleTts(enabled: boolean): Promise<void> {
  return invokeCommand<void>("toggle_tts", { enabled });
}
export function toggleDebugWindow(): Promise<void> {
  return invokeCommand<void>("toggle_debug_window");
}
export function resizePill(expanded: boolean): Promise<void> {
  return invokeCommand<void>("resize_pill", { expanded });
}
export async function getRuntimeFlags(): Promise<RuntimeFlags> {
  const flags = await invokeCommand<RuntimeFlags>("get_runtime_flags");
  return flags ?? { ...DEFAULT_RUNTIME_FLAGS };
}