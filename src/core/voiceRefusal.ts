import { canAllow, takesSteering, type OverlayState } from "./overlayState";
import type { VoiceRefusal } from "./protocol";

/** Said when a spoken yes comes before the question was read: the panel then shows it. No final stop, the line adds one. */
export const READ_FIRST = "Read the question in the panel first. Then say yes or press Allow";
/** Said instead where the panel can never offer Allow, because the question's picture cannot be shown. */
export const CANNOT_ALLOW = "This question cannot be allowed. Say no or press Skip";

/** What to say of the open question when a spoken yes cannot count for it. */
export const unreadAlert = ({ confirm }: OverlayState): string => (confirm?.picture === "missing" ? CANNOT_ALLOW : READ_FIRST);

/** Whether this alert is about the open question, so that it goes when the question does. */
export const aboutQuestion = (alert: string): boolean => alert === READ_FIRST || alert === CANNOT_ALLOW;

/**
 * Why a spoken yes or no to question `id` does not count, or `null` when it goes on as its button would. A yes needs
 * all that Allow needs. A no is always taken while its question is there.
 */
export function answerRefusal(state: OverlayState, task: string, id: string, allow: boolean): VoiceRefusal | null {
  if (!state.voiceApprovals || state.sharing.kind !== "all") return "off";
  if (state.task !== task || state.confirm?.id !== id) return "gone";
  if (!allow) return null;
  if (state.phase !== "confirm") return "gone"; // paused on it: no button allows it either
  // A new instruction may withdraw the question, so nothing the person reads now is worth a yes yet.
  if (state.steering?.state === "sending") return "busy";
  return canAllow(state) ? null : "look";
}

/** Why a spoken change does not reach `task`, or `null` when it goes on as typed words would. */
export function steerRefusal(state: OverlayState, task: string, text: string): Exclude<VoiceRefusal, "look"> | null {
  if (state.sharing.kind !== "all") return "off";
  if (state.task !== task || !takesSteering(state) || text === "") return "gone";
  return state.steering?.state === "sending" ? "busy" : null;
}
