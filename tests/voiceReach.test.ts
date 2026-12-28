// @vitest-environment jsdom
// Nothing on the page promises that voice works on tasks before the app that runs can do it.
import { beforeEach, describe, expect, it } from "vitest";
import { initialState, reduce, type OverlayInput, type OverlayState } from "../src/core/overlayState";
import { ONLY_TALKS, VoiceDrawer } from "../src/ui/voiceDrawer";
import { askReach, FULL_REACH, reachOf, TALK_ONLY } from "../src/ui/voiceReach";
import type { VoiceKey } from "../src/ui/voiceChecklist";
import { FakeVoiceSetup, settle, text } from "./fakeVoiceSetup";

const READY: VoiceKey = { state: "ready", variables: [], demo: false };
const TALKS: VoiceKey = { ...READY, audioOnlyBlocked: false };

describe("what cloud voice can do here", () => {
  it.each<[string, VoiceKey | null, boolean, object]>([
    ["no answer, on Windows", null, true, TALK_ONLY],
    ["Demo, on Windows", { ...READY, demo: true }, true, TALK_ONLY],
    ["a build that only talks", TALKS, true, TALK_ONLY],
    ["a build that only talks, with choices that block it", { ...READY, audioOnlyBlocked: true, earlyStart: true }, true, TALK_ONLY],
    ["a build that works on tasks", READY, true, { tasks: true, early: false }],
    ["a build that also starts early", { ...READY, earlyStart: true }, true, FULL_REACH],
    ["no answer, elsewhere", null, false, FULL_REACH],
    ["Demo, elsewhere", { ...READY, demo: true }, false, FULL_REACH],
    ["a ready key, elsewhere", READY, false, FULL_REACH],
  ])("%s", (_name, key, windows, reach) => {
    expect(reachOf(key, windows)).toEqual(reach);
  });

  it("asks for the saved voice, and nothing at all away from Windows", async () => {
    const asked: string[] = [];
    const key = async (source: string): Promise<VoiceKey> => (asked.push(source), READY);
    expect(await askReach({ key }, "qwen")).toEqual(FULL_REACH);
    expect(asked).toEqual([]);
    for (const source of ["qwen", "dictation", null] as const) await askReach({ key, windows: true }, source);
    expect(asked).toEqual(["qwen", "gemini", "gemini"]);
    expect(await askReach({ key: async () => { throw new Error("Private mode"); }, windows: true }, null)).toEqual(TALK_ONLY);
  });
});

describe("the picture boxes in the Voice drawer", () => {
  let api: FakeVoiceSetup;
  let drawer: VoiceDrawer;
  const state = (inputs: OverlayInput[]): OverlayState => inputs.reduce(reduce, initialState());
  const opened = state([{ type: "ui/open" }, { type: "ui/toggleDrawer", drawer: "voice" }]);
  const box = (part: string): HTMLInputElement => document.querySelector(`[data-part=${part}]`) as HTMLInputElement;
  const shown = (): string[] =>
    ["cloud-screen-task", "cloud-screen-idle"].filter((part) => !(box(part).closest("label") as HTMLElement).hidden);
  const both = ["cloud-screen-task", "cloud-screen-idle"];

  function build(windows: boolean, key: VoiceKey): void {
    api = new FakeVoiceSetup();
    if (windows) api.windows = true;
    for (const id of ["gemini", "openai", "openrouter", "qwen"]) api.keys[id] = { ...key };
    document.body.replaceChildren();
    drawer = new VoiceDrawer(() => {}, { available: true, setup: api });
    document.body.append(drawer.node);
    drawer.update(opened);
  }
  const pick = (id: string): void => document.querySelector<HTMLButtonElement>(`[data-source=${id}]`)?.click();
  beforeEach(() => build(true, TALKS));

  it.each(["gemini", "openai", "openrouter", "qwen"])("stay away from %s where it only talks, which the panel says", async (id) => {
    pick(id);
    expect(shown()).toEqual([]);
    await settle();
    expect(shown()).toEqual([]);
    expect(text("[data-part=voice-billing]")).toContain(ONLY_TALKS);
  });

  it("wait for the answer on Windows, and come with it", async () => {
    build(true, READY);
    const answer = api.holdKey();
    pick("gemini");
    await settle();
    expect(shown()).toEqual([]);
    answer();
    await settle();
    expect(shown()).toEqual(both);
    expect(text("[data-part=voice-billing]")).not.toContain(ONLY_TALKS);
  });

  it("stay away when the app cannot say, without a claim that voice only talks", async () => {
    api.broken = true;
    pick("gemini");
    await settle();
    expect(shown()).toEqual([]);
    expect(text("[data-part=voice-billing]")).not.toContain(ONLY_TALKS);
  });

  it("show at once elsewhere", () => {
    build(false, READY);
    pick("gemini");
    expect(shown()).toEqual(both);
  });

  it("leave one ticked earlier in sight, to be cleared", async () => {
    build(true, { ...READY, audioOnlyBlocked: true });
    const saved = { ...opened, voicePictures: { gemini: { task: false, idle: true } } };
    drawer.update(saved);
    pick("gemini");
    await settle();
    expect(shown()).toEqual(["cloud-screen-idle"]);
    expect(box("cloud-screen-idle").checked).toBe(true);
    drawer.update(opened);
    expect(shown()).toEqual([]);
  });

  it("belong to the GPT-Live preview as before: it asks for its own consent", async () => {
    pick("gpt-live");
    await settle();
    expect(shown()).toEqual(both);
    expect(text("[data-part=voice-billing]")).not.toContain(ONLY_TALKS);
  });
});
