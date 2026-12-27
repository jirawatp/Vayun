import type { OverlayState, Phase } from "./overlayState";
import { adoptedRequest, isRunning } from "./overlayState";
import type { OverlayMode } from "./protocol";

export interface HistoryRecord {
  /** Used by the desktop to check the task's original scope. Never stored in the history file. */
  task: string;
  request: string;
  mode: OverlayMode;
  outcome: "done" | "failed" | "stopped";
  summary: string;
  steps: number;
  durationMs: number;
}

/** What the desktop shell must do because the overlay changed. */
export type WindowEffect =
  | { type: "show" }
  | { type: "hide" }
  | { type: "takeFocus" }
  | { type: "returnFocus" }
  | { type: "escape"; on: boolean }
  | { type: "record"; entry: HistoryRecord };

function outcomeOf(prev: OverlayState, next: OverlayState): HistoryRecord["outcome"] | null {
  if (!isRunning(prev.phase)) return null;
  if (next.phase === "done" || next.phase === "failed") return next.phase;
  if (next.phase === "stopped" || next.phase === "idle") return "stopped";
  if (next.phase === "prompt" && prev.steps.length > 0) return "stopped"; // withdrawn, after it had done something
  return null;
}

function record(prev: OverlayState, next: OverlayState): WindowEffect[] {
  const outcome = outcomeOf(prev, next);
  if (outcome === null || prev.task === null || prev.shared !== null || prev.sharing.kind !== "all") return [];
  const summary = outcome === "stopped" ? "" : next.message;
  // The running state holds the elapsed time: stopping a task forgets it in the next state.
  const entry = { task: prev.task, request: adoptedRequest(prev), mode: prev.mode, outcome, summary, steps: prev.steps.length, durationMs: Math.max(0, Math.round(prev.elapsedMs)) };
  return [{ type: "record", entry }];
}

/** Phases where the bar may hold the keyboard; leaving them for the agent's work hands it back. */
const YOUR_MOVE: readonly Phase[] = ["prompt", "paused", "confirm"];

/** True while the bar holds the keyboard: the prompt, or a panel the person opened. */
const holdsKeyboard = (state: OverlayState): boolean => state.phase !== "idle" && state.focused;

/** The shell's side of a state change. Pure, so the rules can be tested without windows. */
export function windowEffects(prev: OverlayState, next: OverlayState): WindowEffect[] {
  if (prev === next) return [];
  const effects: WindowEffect[] = [];
  const wasRunning = isRunning(prev.phase);
  const running = isRunning(next.phase);
  if (prev.phase === "idle" && next.phase !== "idle") effects.push({ type: "show" });
  if (holdsKeyboard(next) && !holdsKeyboard(prev)) effects.push({ type: "takeFocus" });
  const handedBack = YOUR_MOVE.includes(prev.phase) && running && !YOUR_MOVE.includes(next.phase);
  const letGo = holdsKeyboard(prev) && !holdsKeyboard(next) && next.phase !== "idle";
  // A stopped task's notice stays on screen a few seconds, but the keyboard goes back at once, as when the bar hid.
  const stoppedNow = next.phase === "stopped" && prev.phase !== "stopped";
  if (handedBack || letGo || stoppedNow) effects.push({ type: "returnFocus" });
  if (running !== wasRunning) effects.push({ type: "escape", on: running });
  effects.push(...record(prev, next));
  if (next.phase === "idle" && prev.phase !== "idle") effects.push({ type: "hide" }, { type: "returnFocus" });
  return effects;
}
