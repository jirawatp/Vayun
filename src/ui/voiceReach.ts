// What cloud voice can do in the app that runs now. Every setting, box and text that promises more than talking asks here.
import type { VoiceKey, VoiceSetupApi, VoiceSource } from "./voiceChecklist";

export interface VoiceReach {
  /** Voice works on tasks: it starts, changes, pauses and stops one, answers its questions and may get pictures. */
  tasks: boolean;
  /** It can also begin a task before the sentence ends. */
  early: boolean;
}

export const FULL_REACH: VoiceReach = { tasks: true, early: true };
export const TALK_ONLY: VoiceReach = { tasks: false, early: false };

/** The app said that voice only talks. It sends the field as long as that is so, and stops once voice works on tasks. */
export const onlyTalks = (key: VoiceKey | null): boolean => key?.audioOnlyBlocked !== undefined;

/**
 * What to promise after this answer to `voice_key`, or after none (`null`). Only a Windows build may be one that just
 * talks, so without an answer that settles it (it failed, Private mode, Demo) nothing more is promised there.
 */
export function reachOf(key: VoiceKey | null, windows: boolean): VoiceReach {
  if (onlyTalks(key)) return TALK_ONLY;
  if (!windows) return FULL_REACH;
  if (key === null || key.demo) return TALK_ONLY;
  return { tasks: true, early: key.earlyStart === true };
}

/** Asks the app, on Windows only: elsewhere a look for the key could make the keychain ask the person. */
export async function askReach({ key, windows = false }: Pick<VoiceSetupApi, "key" | "windows">, source: VoiceSource | null): Promise<VoiceReach> {
  if (!windows) return FULL_REACH;
  const asked = source === null || source === "dictation" ? "gemini" : source; // each voice answers the same
  return reachOf(await key(asked).catch(() => null), windows);
}
