import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { chosenIn, initialState, preferencesIn, reduce, type OverlayState } from "../src/core/overlayState";
import type { AgentCommand, AgentEvent, VoiceProvider } from "../src/core/protocol";
import { Controller, type VoiceKeeper } from "../src/ui/controller";
import { VoiceDrawer } from "../src/ui/voiceDrawer";

const STORED = { micOn: true, defaultView: "pill", privateMode: false, privateApp: null } as const;
const PICTURES: OverlayState["voicePictures"] = { qwen: { task: true, idle: false }, gemini: { task: true, idle: true } };

let sent: AgentCommand[];
let kept: unknown[];
let failWith: string | null;
let deliver: (event: AgentEvent) => void;
let bars: Controller[];

const save = async (what: unknown): Promise<void> => {
  kept.push(what);
  if (failWith !== null) throw new Error(failWith);
};
const KEEPER: VoiceKeeper = { on: (source) => save({ on: source }), pictures: (source, pictures) => save({ source, ...pictures }) };

/** A bar whose core starts `starts` with it. */
function barWith(starts: VoiceProvider | null, keepVoice: VoiceKeeper | undefined = KEEPER): Controller {
  const bar = new Controller({
    transport: { send: (command) => sent.push(command), onEvent: (listener) => { deliver = listener; return () => {}; } },
    render: () => {}, clock: () => 0, newTaskId: () => "t1", openPane: () => {},
    voiceOnOpen: async () => starts, keepVoice, preferences: { micOn: true, voiceApprovals: true, voicePictures: PICTURES },
  });
  bars.push(bar);
  return bar;
}
const says = (on: boolean): void => deliver({ type: "live_voice", on, connected: on, spent_usd: 0, reason: "" });

beforeEach(() => {
  [sent, kept, bars, failWith] = [[], [], [], null];
});
afterEach(() => bars.forEach((bar) => bar.dispose()));

it("the settings give the bar the ticked pictures, at start and after a change, and none where none were kept", () => {
  expect(preferencesIn({ ...STORED, voicePictures: PICTURES }).voicePictures).toEqual(PICTURES);
  expect(chosenIn({ ...STORED, privateMode: true, voicePictures: PICTURES }).voicePictures).toEqual(PICTURES);
  expect(preferencesIn(STORED).voicePictures).toEqual({});
});

describe("the voice that starts with the bar", () => {
  it.each<[VoiceProvider, object]>([
    ["qwen", { voice_screen: true }],
    ["gemini", { voice_screen: true, voice_screen_idle: true }],
    ["openai", {}],
  ])("%s gets the pictures ticked for it, and saves nothing", async (provider, pictures) => {
    barWith(provider).handle({ type: "open" });
    await vi.waitFor(() => expect(sent).toEqual([{ type: "set_live_voice", on: true, voice_provider: provider, voice_answers: true, ...pictures }]));
    expect(kept).toEqual([]);
  });

  it("keeps its pictures when the bar closes and opens again", async () => {
    const bar = barWith("qwen");
    for (let opening = 1; opening <= 2; opening++) {
      bar.handle({ type: "open" });
      await vi.waitFor(() => expect(sent.filter((line) => line.type === "set_live_voice" && line.on && line.voice_screen)).toHaveLength(opening));
      says(true);
      bar.handle({ type: "close" });
      says(false);
    }
    expect(kept).toEqual([]);
  });

  it("is kept off once the person turns it off or cancels it", async () => {
    const bar = barWith("qwen");
    bar.handle({ type: "open" });
    await vi.waitFor(() => expect(bar.current.liveVoice.opening).toBe("qwen"));
    bar.handle({ type: "toggleLiveVoice" });
    expect(kept).toEqual([{ on: null }]);
  });
});

describe("the switch", () => {
  it("is kept on with its provider, and off", () => {
    const bar = barWith(null);
    bar.handle({ type: "open" });
    bar.handle({ type: "toggleLiveVoice", provider: "openai" });
    expect(kept).toEqual([{ on: "openai" }]);
    says(true);
    bar.handle({ type: "toggleLiveVoice" });
    expect(kept).toEqual([{ on: "openai" }, { on: null }]);
  });

  it("never keeps the GPT-Live preview on: each session needs its own consent", () => {
    const bar = barWith(null);
    bar.handle({ type: "open" });
    bar.handle({ type: "toggleLiveVoice", provider: "gpt-live", continuous: true });
    expect(bar.current.liveVoice.opening).toBe("gpt-live");
    deliver({ type: "live_voice", voice_provider: "gpt-live", on: true, connected: true, spent_usd: 0, reason: "" });
    bar.handle({ type: "toggleLiveVoice" });
    expect(sent.at(-1)).toEqual({ type: "set_live_voice", on: false, why: "switch" });
    expect(kept).toEqual([]);
  });

  it("keeps nothing where voice may not start", () => {
    const bar = barWith(null);
    bar.handle({ type: "open" });
    bar.handle({ type: "submit", text: "Open Notes" });
    bar.handle({ type: "toggleLiveVoice", provider: "qwen" });
    expect(kept).toEqual([]);
  });
});

describe("a choice", () => {
  const TICKED = { type: "keepPictures", provider: "qwen", pictures: { task: false, idle: true } } as const;

  it("says when it could not be saved, until the next one is", async () => {
    failWith = "The disk is full";
    const bar = barWith(null);
    bar.handle({ type: "open" });
    bar.handle(TICKED);
    await vi.waitFor(() => expect(bar.current.unsaved).toBe("The disk is full"));
    failWith = null;
    bar.handle({ type: "toggleLiveVoice", provider: "qwen" });
    await vi.waitFor(() => expect(bar.current.unsaved).toBe(""));
  });

  it("is kept for its provider, with the others as they were", () => {
    const bar = barWith(null);
    bar.handle(TICKED);
    expect(bar.current.voicePictures).toEqual({ ...PICTURES, qwen: TICKED.pictures });
    expect(kept).toEqual([{ source: "qwen", ...TICKED.pictures }]);
  });

  it("works with nowhere to save, as in the browser preview", () => {
    const bar = new Controller({
      transport: { send: () => {}, onEvent: () => () => {} }, render: () => {}, clock: () => 0, newTaskId: () => "t1", openPane: () => {},
    });
    bars.push(bar);
    bar.handle({ type: "open" });
    bar.handle(TICKED);
    for (let click = 0; click < 2; click++) bar.handle({ type: "toggleLiveVoice", provider: "qwen" });
    expect(bar.current.voicePictures).toEqual({ qwen: TICKED.pictures });
  });
});

describe("the picture boxes", () => {
  let drawer: VoiceDrawer;
  let intents: unknown[];
  let state: OverlayState;
  const box = (part: string): HTMLInputElement => drawer.node.querySelector(`[data-part=cloud-screen-${part}]`) as HTMLInputElement;
  const ticks = (): boolean[] => [box("task").checked, box("idle").checked];
  const pick = (id: VoiceProvider): void => (drawer.node.querySelector(`[data-source=${id}]`) as HTMLButtonElement).click();

  beforeEach(() => {
    intents = [];
    drawer = new VoiceDrawer((intent) => intents.push(intent), { available: true });
    document.body.replaceChildren(drawer.node);
    state = reduce(initialState({ voicePictures: PICTURES }), { type: "ui/open" });
    drawer.update(state);
  });

  it("show each provider's own ticks, also after the bar closed", () => {
    pick("qwen");
    expect(ticks()).toEqual([true, false]);
    pick("openai");
    expect(ticks()).toEqual([false, false]);
    pick("gemini");
    drawer.reset();
    drawer.update(reduce(reduce(state, { type: "ui/close" }), { type: "ui/open" }));
    expect(ticks()).toEqual([true, true]);
  });

  it("are kept as soon as one is clicked", () => {
    pick("qwen");
    box("idle").click();
    expect(intents).toEqual([{ type: "keepPictures", provider: "qwen", pictures: { task: true, idle: true } }]);
  });

  it("start unticked for the GPT-Live preview, which keeps none", () => {
    pick("gemini");
    pick("gpt-live");
    expect(ticks()).toEqual([false, false]);
    box("idle").click();
    expect(intents).toEqual([]);
    drawer.update(state);
    expect(ticks()).toEqual([false, true]);
  });

  it("are unticked in Private mode", () => {
    pick("gemini");
    drawer.update({ ...state, sharing: { kind: "app", app: "Mail" } });
    expect(ticks()).toEqual([false, false]);
  });
});
