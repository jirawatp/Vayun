import type { Intent } from "./intent";
import { awaitsInvite, blocksDictation, canAllow, isRunning, type OverlayState } from "./overlayState";
import { ACTIONS, isGlobal, sameKeys, type Bindings } from "./shortcuts";

/** How much of the keyboard the overlay claims: more shortcuts are live the more is going on. */
export type Activity = "idle" | "prompt" | "running";

export function activityOf(state: OverlayState): Activity {
  if (state.phase === "idle") return "idle";
  return isRunning(state.phase) ? "running" : "prompt";
}

/** What the mic and its key do: start dictation that waits for the person, else turn the mic on or off. */
export const micIntent = (state: OverlayState): Intent | null =>
  // The mic is greyed out while a task runs or Cloud voice has the microphone.
  isRunning(state.phase) || blocksDictation(state.liveVoice) ? null : { type: awaitsInvite(state) ? "open" : "toggleMic" };

/** Turns a global shortcut into what it means right now, or `null` when it means nothing. */
export function routeShortcut(action: string, state: OverlayState): Intent | null {
  const running = isRunning(state.phase);
  switch (action) {
    case "review":
      // A click by the mascot only opens the panel. A late click must not start voice or dismiss anything.
      return state.phase === "confirm" || state.phase === "paused" ? { type: "open", remote: true } : null;
    case "toggle":
      return state.phase !== "idle" && state.focused ? { type: "close" } : { type: "open" };
    case "pause":
      if (!running) return null;
      if (state.phase !== "paused") return { type: "pause" };
      return state.resumable ? { type: "resume" } : null;
    case "mic":
      return micIntent(state);
    case "modeAct":
      return { type: "setMode", mode: "act" };
    case "modeDry":
      return { type: "setMode", mode: "dry" };
    case "modeGuide":
      return { type: "setMode", mode: "guide" };
    case "modeBackground":
      return { type: "setMode", mode: "background" };
    case "allow":
      // A question sent with a picture is allowed only once the picture is on screen.
      return canAllow(state) ? { type: "answer", allow: true } : null;
    case "skip":
      return state.phase === "confirm" ? { type: "answer", allow: false } : null;
    case "rerun":
      return state.phase === "failed" || state.phase === "done" ? { type: "retry" } : null;
    case "history":
      return { type: "toggleDrawer", drawer: "history" };
    case "settings":
      return { type: "openPane", pane: "models" };
    case "stop":
      return running ? { type: "stop" } : null;
    default:
      return null;
  }
}

/** Turns keys pressed in the focused panel into what they mean right now, or `null`. */
export function routeKey(keys: string, bindings: Bindings, state: OverlayState): Intent | null {
  const action = ACTIONS.find((candidate) => !isGlobal(candidate) && sameKeys(bindings[candidate], keys));
  return action === undefined ? null : routeShortcut(action, state);
}
