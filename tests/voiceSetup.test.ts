import { beforeEach, describe, expect, it } from "vitest";
import { initialState, reduce, type OverlayInput, type OverlayState } from "../src/core/overlayState";
import type { Intent } from "../src/core/intent";
import { VoiceDrawer } from "../src/ui/voiceDrawer";
import { CLOUD_SOURCES, type VoiceSource, VoiceChecklist } from "../src/ui/voiceChecklist";
import { button, FakeVoiceSetup, settle, text } from "./fakeVoiceSetup";

let api: FakeVoiceSetup;
beforeEach(() => {
  document.body.innerHTML = "";
  api = new FakeVoiceSetup();
});

describe("the checklist", () => {
  let list: VoiceChecklist;
  let changes: number;
  beforeEach(async () => {
    changes = 0;
    list = new VoiceChecklist(api, () => void changes++, () => {});
    document.body.append(list.node);
    list.show(CLOUD_SOURCES.gemini);
    await settle();
  });

  it("asks before it uses a key found on this computer", async () => {
    expect(text("[data-part=voice-key]")).toContain("Found GEMINI_API_KEY on this computer");
    expect([api.source, list.ready]).toEqual(["dictation", false]);
    button("Use this key").click();
    await settle();
    expect(api.source).toBe("gemini");
    expect(text("[data-part=voice-key]")).toBe("Gemini key added");
  });

  it("downloads the models only on a click, shows how far it is, and is ready after", async () => {
    button("Use this key").click();
    await settle();
    expect(text("[data-part=voice-models]")).toContain("135 MB from GitHub");
    expect(api.downloads).toBe(0);
    button("Download").click();
    expect(text("[data-part=voice-models]")).toContain(" 0%");
    api.progress(27, 100);
    expect(text("[data-part=voice-models]")).toContain("27%");
    expect(list.ready).toBe(false);
    api.finish();
    await settle();
    expect(text("[data-part=voice-models]")).toBe("Speech models are on this computer");
    expect([list.ready, changes > 0]).toEqual([true, true]);
    expect(text("strong")).toBe("Cloud voice is ready");
  });

  it("follows a download that another window started, and checks again when it ends", async () => {
    api.progress(40, 100);
    expect(text("[data-part=voice-models]")).toContain("40%");
    list.show(CLOUD_SOURCES.openai);
    await settle();
    expect(text("[data-part=voice-models]")).toContain("40%");
    api.finish();
    await settle();
    expect(text("[data-part=voice-models]")).toBe("Speech models are on this computer");
    expect(api.downloads).toBe(0);
  });

  it.each(["gemini", "openai", "openrouter", "qwen"] as const)("checks and downloads only the detector for the %s preview before choosing that voice", async (source) => {
    api.missing = { missingBytes: 643_854, problem: null };
    if (source === "openrouter") api.keys.openrouter = { state: "found", variables: ["OPENROUTER_API_KEY"], demo: false };
    list.show(CLOUD_SOURCES[source]);
    await settle();
    expect(api.checkedModels).toEqual(["gemini", source]);
    expect(api.source).toBe("dictation");
    expect(text("[data-part=voice-models]")).toContain("speech detector, 644 KB from GitHub");
    expect(text("[data-part=voice-models]")).not.toContain("stop");
    expect(api.downloads).toBe(0);
    button("Download").click();
    expect(api.downloadedFor).toEqual([source]);
    api.finish();
    await settle();
    expect(api.checkedModels.at(-1)).toBe(source);
    expect(api.source).toBe("dictation");
    expect(list.ready).toBe(false);
  });

  it("ignores a stale model result after switching providers, even after returning to the same voice", async () => {
    let late = (): void => {};
    api.models = () => new Promise((done) => {
      late = () => done({ missingBytes: 0, problem: null });
    });
    api.source = "openai";
    list.show(CLOUD_SOURCES.openai);
    api.models = async () => ({ missingBytes: 643_854, problem: null });
    list.show(CLOUD_SOURCES.gemini);
    list.show(CLOUD_SOURCES.openai);
    await settle();
    late();
    await settle();
    expect(list.ready).toBe(false);
    expect(text("[data-part=voice-models]")).toContain("644 KB from GitHub");
  });

  it("says that a download runs already, then shows how far it is", async () => {
    api.download = async () => Promise.reject(new Error("The speech models are already downloading."));
    button("Download").click();
    await settle();
    expect(text("[data-part=voice-models]")).toContain("already downloading");
    api.progress(41, 100);
    expect(text("[data-part=voice-models]")).toBe("Downloading the speech models: 41%");
  });

  it("drops the word of another window's download once the models are there, and on opening again", async () => {
    api.download = async () => Promise.reject(new Error("The speech models are already downloading."));
    button("Download").click();
    await settle();
    list.show(CLOUD_SOURCES.gemini);
    await settle();
    expect(text("[data-part=voice-models]")).not.toContain("already downloading");
    button("Download").click();
    await settle();
    api.finish();
    await settle();
    expect(text("[data-part=voice-models]")).toBe("Speech models are on this computer");
  });

  it("says why a download failed and offers it again", async () => {
    button("Download").click();
    api.fail("Couldn't download the models: no route to host");
    await settle();
    expect(text("[data-part=voice-models]")).toContain("no route to host");
    expect(button("Download").disabled).toBe(false);
  });

  it("keeps a pasted key while a download goes on, stores it once, on Enter, and picks that voice", async () => {
    api.keys.openai = { state: "missing", variables: ["OPENAI_API_KEY"], demo: false };
    list.show(CLOUD_SOURCES.openai);
    await settle();
    expect(text("[data-part=voice-key]")).toContain("platform.openai.com/api-keys");
    const input = document.querySelector("input[type=password]") as HTMLInputElement;
    input.value = " sk-test ";
    button("Download").click();
    api.progress(1, 100);
    expect(document.querySelector("input[type=password]")).toBe(input);
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
    expect([input.disabled, button("Save key").disabled]).toEqual([true, true]);
    await settle();
    expect([api.stored, api.source]).toEqual([[["OPENAI_API_KEY", "sk-test"]], "openai"]);
    expect(text("[data-part=voice-key]")).toBe("OpenAI key added");
    expect(document.body.innerHTML).not.toContain("sk-test");
  });

  it("does not store an empty key, and says when one could not be stored", async () => {
    api.keys.openai = { state: "missing", variables: ["OPENAI_API_KEY"], demo: false };
    list.show(CLOUD_SOURCES.openai);
    await settle();
    button("Save key").click();
    await settle();
    expect(api.stored).toEqual([]);
    api.refuse = "The keychain is locked";
    (document.querySelector("input[type=password]") as HTMLInputElement).value = "sk-test";
    button("Save key").click();
    await settle();
    expect(text("[data-part=voice-key]")).toContain("The keychain is locked");
    expect(api.source).toBe("dictation");
  });

  it("names the variables a workspace provider lacks, with no field to paste them in", async () => {
    list.show(CLOUD_SOURCES.qwen);
    await settle();
    expect(text("[data-part=voice-key]")).toContain("Set DASHSCOPE_REGION, DASHSCOPE_WORKSPACE_ID in your shell");
    expect(text("[data-part=voice-key]")).toContain("cn-beijing or ap-southeast-1");
    expect(document.querySelector("input[type=password]")).toBeNull();
  });

  it("requires a separate choice before a configured Qwen workspace is ready", async () => {
    api.keys.qwen = { state: "found", variables: ["DASHSCOPE_API_KEY", "DASHSCOPE_REGION", "DASHSCOPE_WORKSPACE_ID"], demo: false };
    api.missing = { missingBytes: 0, problem: null };
    api.source = "openai";
    list.show(CLOUD_SOURCES.qwen);
    await settle();
    expect([list.ready, api.source]).toEqual([false, "openai"]);
    button("Use this key").click();
    await settle();
    expect([list.ready, api.source]).toEqual([true, "qwen"]);
    expect(api.stored).toEqual([]);
  });

  it("explains an audio-only restriction even with a ready key and detector", async () => {
    api.keys.qwen = { state: "ready", variables: [], demo: false, audioOnlyBlocked: true };
    api.missing = { missingBytes: 0, problem: null };
    list.show(CLOUD_SOURCES.qwen);
    await settle();
    expect(list.ready).toBe(false);
    expect(text("strong")).toContain("audio only");
    expect(text("strong")).toContain("Approve confirmations by voice");
  });

  it("discards a stale Qwen key result after switching away and back", async () => {
    let late = (): void => {};
    const current = api.key;
    api.missing = { missingBytes: 0, problem: null };
    api.key = () => new Promise((done) => {
      late = () => done({ state: "ready", variables: [], demo: false });
    });
    list.show(CLOUD_SOURCES.qwen);
    api.key = current;
    list.show(CLOUD_SOURCES.openai);
    list.show(CLOUD_SOURCES.qwen);
    await settle();
    late();
    await settle();
    expect(list.ready).toBe(false);
    expect(text("[data-part=voice-key]")).toContain("DASHSCOPE_WORKSPACE_ID");
    expect(api.source).toBe("dictation");
  });

  it("ignores a late answer for a voice picked earlier", async () => {
    const late = api.holdKey();
    list.show(CLOUD_SOURCES.gemini);
    list.show(CLOUD_SOURCES.qwen);
    await settle();
    late();
    await settle();
    expect(text("[data-part=voice-key]")).toContain("DASHSCOPE_REGION");
  });

  it("says that Demo has no cloud voice, whatever is set up", async () => {
    api.keys.gemini = { state: "ready", variables: ["GEMINI_API_KEY"], demo: true };
    api.missing = { missingBytes: 0, problem: null };
    list.show(CLOUD_SOURCES.gemini);
    await settle();
    expect(text("[data-part=voice-key]")).toContain("Demo");
    expect(list.ready).toBe(false);
  });

  it("offers no download that cannot help", async () => {
    api.missing = { missingBytes: 5, problem: "Python packages are not installed: sherpa_onnx." };
    list.show(CLOUD_SOURCES.gemini);
    await settle();
    expect(text("[data-part=voice-models]")).toContain("sherpa_onnx");
    expect(() => button("Download")).toThrow();
  });

  it("does not claim to know when it could not check", async () => {
    api.broken = true;
    list.show(CLOUD_SOURCES.gemini);
    await settle();
    expect(list.ready).toBeNull();
    expect(text("[data-part=voice-models]")).toContain("the runtime did not answer");
  });
});

describe("the Voice drawer", () => {
  let drawer: VoiceDrawer;
  let intents: Intent[];
  const state = (inputs: OverlayInput[]): OverlayState => inputs.reduce(reduce, initialState());
  const opened = state([{ type: "ui/open" }, { type: "ui/toggleDrawer", drawer: "voice" }]);
  const pictures = { gemini: { task: false, idle: true } };
  const withPictures: OverlayState = { ...opened, voicePictures: pictures };
  const checklist = (): HTMLElement => document.querySelector("[data-part=voice-checklist]") as HTMLElement;
  const source = (id: string): HTMLButtonElement => document.querySelector(`[data-source=${id}]`) as HTMLButtonElement;
  beforeEach(() => {
    intents = [];
    drawer = new VoiceDrawer((intent) => intents.push(intent), { available: true, setup: api });
    document.body.append(drawer.node);
  });

  it("looks for no key until the drawer is open", async () => {
    drawer.update(state([{ type: "ui/open" }]));
    await settle();
    expect(api.asked).toEqual([]);
  });

  it("explains the two OpenRouter audio requests before the person turns voice on", async () => {
    drawer.update(opened);
    source("openrouter").click();
    await settle();
    expect(document.body.textContent).toContain("OpenRouter and OpenAI for conversation and again for transcription");
    expect(document.body.textContent).toContain("Both are billed to your OpenRouter key");
    expect(intents).toEqual([]);
  });

  it("opens on Dictation until a cloud voice is saved", async () => {
    drawer.update(opened);
    await settle();
    expect(source("local").getAttribute("aria-pressed")).toBe("true");
  });

  it("opens on the voice picked in setup, still off", async () => {
    api.source = "gemini";
    drawer.update(opened);
    await settle();
    expect(source("gemini").getAttribute("aria-pressed")).toBe("true");
    expect(intents).toEqual([]);
  });

  it("says what is missing, and lets cloud voice be turned on once nothing is", async () => {
    drawer.update(opened);
    source("gemini").click();
    await settle();
    expect(text("[data-part=voice-checklist]")).toContain("2 things left to set up");
    expect(button("Turn on cloud voice").disabled).toBe(true);
    button("Use this key").click();
    button("Download").click();
    api.finish();
    await settle();
    expect(button("Turn on cloud voice").disabled).toBe(false);
    expect((document.querySelector("[data-part=voice-checklist]") as HTMLElement).hidden).toBe(true);
    button("Turn on cloud voice").click();
    expect(intents).toEqual([{ type: "toggleLiveVoice", provider: "gemini", screen: false, screenIdle: false }]);
  });

  it("asks again when the drawer opens again, and not on every draw", async () => {
    drawer.update(opened);
    source("gemini").click();
    await settle();
    const before = api.asked.length;
    drawer.update({ ...opened, draft: "a" });
    drawer.update({ ...opened, draft: "ab" });
    await settle();
    expect(api.asked.length).toBe(before);
    drawer.update({ ...opened, drawer: null });
    drawer.update(opened);
    await settle();
    expect(api.asked.length).toBeGreaterThan(before);
  });

  it.each(["gemini", "qwen", "openai", "openrouter"] as const)("keeps %s selectable and blocks only starting until audio-only choices are restored", async (id) => {
    api.missing = { missingBytes: 0, problem: null };
    api.keys[id] = { state: "found", variables: [], demo: false, audioOnlyBlocked: true };
    const shown = { ...opened, voicePictures: { [id]: { task: true, idle: false } } };
    drawer.update(shown);
    source(id).click();
    await settle();
    expect(button("Turn on cloud voice").disabled).toBe(true);
    expect(checklist().textContent).toContain("audio only");
    button("Use this key").click();
    await settle();
    expect(api.source).toBe(id);
    const reads = api.asked.length;
    drawer.update({ ...opened, voiceApprovals: true });
    expect(button("Turn on cloud voice").disabled).toBe(true);
    drawer.update({ ...opened, voicePictures: { [id]: { task: false, idle: true } } });
    expect(button("Turn on cloud voice").disabled).toBe(true);
    drawer.update(opened);
    expect(button("Turn on cloud voice").disabled).toBe(false);
    expect(api.asked.length).toBe(reads);
    expect(intents).toEqual([]);
  });

  it("does not put the kept voice over one picked before the answer came, or after", async () => {
    api.source = "gemini";
    drawer.update(opened);
    source("qwen").click();
    await settle();
    expect(source("qwen").getAttribute("aria-pressed")).toBe("true");
    drawer.update({ ...opened, drawer: null });
    drawer.update(opened);
    await settle();
    expect(source("qwen").getAttribute("aria-pressed")).toBe("true");
  });

  it("stays on Dictation when that was picked before the kept voice was read", async () => {
    let answer: (kept: VoiceSource) => void = () => {};
    api.chosen = () => new Promise((done) => (answer = done));
    drawer.update(opened);
    source("local").click();
    answer("gemini");
    await settle();
    expect(source("local").getAttribute("aria-pressed")).toBe("true");
    drawer.update({ ...opened, drawer: null });
    drawer.update(opened);
    answer(api.source);
    await settle();
    expect(source("local").getAttribute("aria-pressed")).toBe("true");
  });

  it("keeps a pick made before the first draw", async () => {
    source("qwen").click();
    drawer.update(opened);
    await settle();
    expect(source("qwen").getAttribute("aria-pressed")).toBe("true");
    expect(text("[data-part=voice-key]")).toContain("DASHSCOPE_REGION");
  });

  it("shows the voice in use, not the kept one, when it was turned on elsewhere", async () => {
    api.source = "gemini";
    drawer.update({ ...opened, liveVoice: { ...opened.liveVoice, on: true, provider: "openai" } });
    await settle();
    expect(source("openai").getAttribute("aria-pressed")).toBe("true");
    expect(new Set(api.asked)).toEqual(new Set(["openai"]));
    expect((document.querySelector("[data-part=voice-checklist]") as HTMLElement).hidden).toBe(true);
  });

  it("keeps Dictation when it is picked, so the provider's key is no longer used", async () => {
    api.source = "gemini";
    drawer.update(opened);
    await settle();
    source("local").click();
    await settle();
    expect(api.source).toBe("dictation");
  });

  it("keeps a picked voice whose key is in use already, and no other", async () => {
    api.keys.openai = { state: "ready", variables: ["OPENAI_API_KEY"], demo: false };
    drawer.update(opened);
    source("gemini").click();
    await settle();
    expect(api.source).toBe("dictation");
    source("openai").click();
    await settle();
    expect(api.source).toBe("openai");
    source("gpt-live").click();
    await settle();
    expect(api.asked).not.toContain(null);
    expect(api.source).toBe("openai");
  });

  it("keeps only the last of two quick picks", async () => {
    api.keys.openai = { state: "ready", variables: ["OPENAI_API_KEY"], demo: false };
    drawer.update(opened);
    source("openai").click();
    source("local").click();
    await settle();
    expect(api.source).toBe("dictation");
  });

  it("lets the bridge answer when the setup could not be checked, and says so", async () => {
    api.broken = true;
    drawer.update(opened);
    source("gemini").click();
    await settle();
    expect(button("Turn on cloud voice").disabled).toBe(false);
    expect([checklist().hidden, checklist().textContent?.startsWith("Couldn't check")]).toEqual([false, true]);
  });

  it("asks for a missing key while the models are checked, and when that check fails", async () => {
    let fail: (error: Error) => void = () => {};
    api.models = () => new Promise((_, bad) => (fail = bad));
    drawer.update(opened);
    source("gemini").click();
    await settle();
    const shown = (): unknown[] => [checklist().hidden, button("Turn on cloud voice").disabled, button("Use this key").disabled];
    expect([...shown(), checklist().textContent?.startsWith("Checking")]).toEqual([false, true, false, true]);
    fail(new Error("no answer"));
    await settle();
    expect([...shown(), checklist().textContent?.includes("1 thing left")]).toEqual([false, true, false, true]);
  });

  it("keeps the ticked pictures of a running session when it opens again on the kept voice", async () => {
    const opened = withPictures;
    api.source = "gemini";
    drawer.update(opened);
    await settle();
    const idle = document.querySelector("[data-part=cloud-screen-idle]") as HTMLInputElement;
    expect(idle.checked).toBe(true);
    const talking = { ...opened, liveVoice: { ...opened.liveVoice, on: true, provider: "gemini" as const } };
    for (const next of [talking, { ...talking, drawer: null }, talking]) drawer.update(next);
    await settle();
    expect(idle.checked).toBe(true);
  });

  it("opens on a voice that setup saved since, but never changes a running session's", async () => {
    const opened = withPictures;
    api.source = "gemini";
    drawer.update(opened);
    await settle();
    api.source = "openai";
    const talking = { ...opened, liveVoice: { ...opened.liveVoice, on: true, provider: "gemini" as const } };
    const idle = document.querySelector("[data-part=cloud-screen-idle]") as HTMLInputElement;
    for (const next of [talking, { ...talking, drawer: null }, talking]) drawer.update(next);
    await settle();
    expect([source("gemini").getAttribute("aria-pressed"), idle.checked]).toEqual(["true", true]);
    for (const next of [{ ...opened, drawer: null }, opened]) drawer.update(next);
    await settle();
    expect(source("openai").getAttribute("aria-pressed")).toBe("true");
  });

  it("changes to a voice saved in setup after a pick made here, and to Dictation", async () => {
    api.keys["openai"] = { state: "ready", variables: ["OPENAI_API_KEY"], demo: false };
    drawer.update(opened);
    await settle();
    source("openai").click();
    await settle();
    expect(api.source).toBe("openai");
    const reopen = async (): Promise<void> => {
      for (const next of [{ ...opened, drawer: null }, opened]) drawer.update(next);
      await settle();
    };
    await reopen();
    expect(source("openai").getAttribute("aria-pressed")).toBe("true");
    api.source = "gemini";
    await reopen();
    expect(source("gemini").getAttribute("aria-pressed")).toBe("true");
    api.source = "dictation";
    await reopen();
    expect(source("local").getAttribute("aria-pressed")).toBe("true");
  });

  it("keeps a pick whose key is still missing when it opens again", async () => {
    drawer.update(opened);
    await settle();
    source("gemini").click();
    await settle();
    button("Use this key").click();
    await settle();
    source("qwen").click();
    await settle();
    for (const next of [{ ...opened, drawer: null }, opened]) drawer.update(next);
    await settle();
    expect(source("qwen").getAttribute("aria-pressed")).toBe("true");
  });

  it("offers nothing to click while a task runs", async () => {
    drawer.update(opened);
    source("gemini").click();
    await settle();
    drawer.update({ ...opened, phase: "working" });
    expect(checklist().hidden).toBe(true);
  });

  it("says when a pick could not be saved, until the next one", async () => {
    api.refuse = "The disk is full";
    drawer.update(opened);
    source("local").click();
    await settle();
    expect(text("[data-part=voice-unsaved]")).toBe("Your choice was not saved: The disk is full");
    source("gemini").click();
    expect(text("[data-part=voice-unsaved]")).toBe("");
  });
});
