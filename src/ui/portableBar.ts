import type { Intent } from "../core/intent";
import { takesRequest, type Phase } from "../core/overlayState";
import { modeInfo, type ModeInfo } from "./modes";

/** A URL alone must never label a real desktop session as a simulation. */
export function isPortableBar(params: URLSearchParams, settings: unknown): boolean {
  return params.get("view") === "bar" && params.get("portable") === "1" &&
    typeof settings === "object" && settings !== null && "portableDemo" in settings && settings.portableDemo === true;
}

/** Applies equally to buttons, focused keys and shell shortcuts. Rust checks each command independently. */
export function demoAllows(intent: Intent, phase: Phase): boolean {
  switch (intent.type) {
    case "typed":
      return takesRequest(phase);
    case "submit":
      return takesRequest(phase) && intent.remote === undefined;
    case "setMode":
      return intent.mode !== "background" && intent.remote !== true;
    case "open":
    case "close":
    case "stop":
    case "pause":
    case "resume":
    case "answer":
    case "picture":
    case "seen":
    case "guideNext":
    case "dismiss":
    case "retry":
      return true;
    default:
      return false;
  }
}

/** Keep the input editable if Rust would reject it instead of starting the task. */
export function demoInputError(text: string): string {
  const request = text.trim();
  if (/[^\P{Cc}\t\r\n]/u.test(request)) return "Remove control characters from the request.";
  if (request.length > 8192 || new TextEncoder().encode(request).length > 8192) return "Shorten the request to 8 KB or less.";
  return "";
}

export const DEMO_MODES: readonly ModeInfo[] = [
  { ...modeInfo("act"), hint: "Approve or skip two simulated clicks. Your apps and files stay untouched.", run: "Simulate" },
  { ...modeInfo("dry"), hint: "Preview the export steps without approval prompts.", run: "Preview" },
  { ...modeInfo("guide"), hint: "Walk through the simulated export one step at a time.", run: "Guide" },
];
