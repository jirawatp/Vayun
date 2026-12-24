import { beforeEach, describe, expect, it } from "vitest";
import { loadVoiceSound, saveVoiceSound } from "../src/ui/voiceSound";

describe("the speaker button's saved choice", () => {
  let kept: Map<string, string>;
  const storage = { getItem: (key: string) => kept.get(key) ?? null, setItem: (key: string, value: string) => void kept.set(key, value) };
  beforeEach(() => void (kept = new Map()));

  it("is on before anybody chose", () => expect(loadVoiceSound(storage)).toBe(true));

  it("uses a separate storage key for Vayun", () => {
    saveVoiceSound(storage, false);
    expect([...kept]).toEqual([["vayun.voiceSound", "off"]]);
  });

  it("comes back as it was left", () => {
    for (const on of [false, true]) {
      saveVoiceSound(storage, on);
      expect(loadVoiceSound(storage)).toBe(on);
    }
  });
});
