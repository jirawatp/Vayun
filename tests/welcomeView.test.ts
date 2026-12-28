// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";
import { createWelcomeView, STALE_MS, type Permissions, type WelcomeApi } from "../src/welcome/welcomeView";
import { DEMO_MODEL, type ModelRef } from "../src/core/modelRef";
import { PROVIDER_LIST } from "../src/core/providers";
import type { KeyStatus } from "../src/settings/api";
import { FakeVoiceSetup } from "./fakeVoiceSetup";
import type { ModelChange, ModelChoice } from "../src/settings/modelPicker";

const NONE: Permissions = { accessibility: false, screen: false };
const ALL: Permissions = { accessibility: true, screen: true };

class FakeApi implements WelcomeApi {
  voice: FakeVoiceSetup | null = null;
  dictation = true;
  streaming: WelcomeApi["streaming"] = null;
  /** The variables set in the environment, as the app knows them, and as they are set now. */
  inEnvironment = new Set<string>();
  setNow: string[] = [];
  recheckKeys = async (): Promise<void> => void (this.inEnvironment = new Set(this.setNow));
  granted: Permissions = { ...NONE };
  inUse: ModelRef = { provider: "openrouter", model: "anthropic/claude-haiku-5.5" };
  keyFound = false;
  guides = 0;
  stored: [string, string][] = [];
  closed = false;
  failCheck = false;
  platform = (): "mac" | "windows" => "mac";
  permissions = async (): Promise<Permissions> => {
    if (this.failCheck) throw new Error("Couldn't check permissions: run scripts/start.sh once to set up the agent.");
    return { ...this.granted };
  };
  openGuide = async (): Promise<void> => void this.guides++;
  resets: string[] = [];
  failReset = false;
  resetPermission = async (permission: "accessibility" | "screen"): Promise<void> => {
    if (this.failReset) throw new Error("tccutil: Failed to reset Accessibility approval status");
    this.resets.push(permission);
  };
  customAddress: string | null = null;
  choice = async (): Promise<ModelChoice> => ({ model: this.inUse, customAddress: this.customAddress });
  keyStatus = async (provider: string): Promise<KeyStatus> => {
    const variable = PROVIDER_LIST.find((listed) => listed.id === provider)?.keyVariable ?? null;
    const source = variable === null ? null : this.inEnvironment.has(variable) ? "environment" : this.keyFound ? "keychain" : null;
    return { variable, found: variable === null || source !== null, source, addressFound: false };
  };
  storeKey = async (variable: string, key: string): Promise<void> => {
    this.stored.push([variable, key]);
    this.keyFound = true;
  };
  failSave = false;
  saveModel = async ({ model, customAddress }: ModelChange): Promise<void> => {
    if (this.failSave) throw new Error("The disk is full");
    this.inUse = model;
    if (customAddress !== undefined) this.customAddress = customAddress;
  };
  openShortcut = async (): Promise<string> => "Alt+Space";
  close = (): void => void (this.closed = true);
}

/** A clock the test moves by hand. */
class FakeTimer {
  private tasks: { at: number; every: number | null; fn: () => void; live: boolean }[] = [];
  now = 0;
  every = (ms: number, fn: () => void): (() => void) => {
    const task = { at: this.now + ms, every: ms, fn, live: true };
    this.tasks.push(task);
    return () => void (task.live = false);
  };
  after = (ms: number, fn: () => void): void => void this.tasks.push({ at: this.now + ms, every: null, fn, live: true });
  async advance(ms: number): Promise<void> {
    const end = this.now + ms;
    for (;;) {
      const due = this.tasks.filter((t) => t.live && t.at <= end).sort((a, b) => a.at - b.at)[0];
      if (due === undefined) break;
      this.now = due.at;
      if (due.every === null) due.live = false;
      else due.at += due.every;
      due.fn();
      await flush();
    }
    this.now = end;
  }
}

const flush = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 0));

let root: HTMLElement;
let api: FakeApi;
let timer: FakeTimer;

beforeEach(() => {
  document.body.innerHTML = "";
  root = document.createElement("div");
  document.body.append(root);
  api = new FakeApi();
  timer = new FakeTimer();
});

const start = async (): Promise<void> => {
  await createWelcomeView(root, api, timer);
  await flush();
};
const title = (): string => root.querySelector("h1")?.textContent ?? "";
const button = (label: string): HTMLButtonElement => {
  const found = [...root.querySelectorAll("button")].find((b) => b.textContent === label);
  if (found === undefined) throw new Error(`no button ${label} in: ${root.textContent}`);
  return found;
};
const click = async (label: string): Promise<void> => {
  button(label).click();
  await flush();
};

describe("welcome", () => {
  it("asks for Accessibility first, then Screen Recording, then the model", async () => {
    await start();
    expect(title()).toBe("Let Vayun use your apps");
    expect(root.textContent).toContain("Step 1 of 4");
    await click("Not now");
    expect(title()).toBe("Let Vayun see your screen");
    await click("Not now");
    expect(title()).toBe("Choose your model");
  });

  it("names the helper to turn on, since that is what System Settings lists", async () => {
    await start();
    expect(root.textContent).toContain("Jiuwen CUA");
  });

  it("opens System Settings with the guide", async () => {
    await start();
    await click("Open System Settings");
    expect(api.guides).toBe(1);
  });

  it("moves on by itself once the permission is turned on", async () => {
    await start();
    expect(root.textContent).toContain("Waiting for Accessibility");
    api.granted.accessibility = true;
    await timer.advance(1000);
    expect(root.textContent).toContain("Done");
    await timer.advance(600);
    expect(title()).toBe("Let Vayun see your screen");
  });

  it("offers a reset when the permission still does not arrive", async () => {
    await start();
    expect(root.textContent).not.toContain("Reset and ask again");
    await timer.advance(STALE_MS);
    expect(root.textContent).toContain("another copy of Jiuwen CUA");
    button("Reset and ask again");
  });

  it("does not offer a reset once the permission arrives", async () => {
    await start();
    api.granted.accessibility = true;
    await timer.advance(1000);
    await timer.advance(STALE_MS);
    expect(title()).toBe("Let Vayun see your screen");
    expect(root.textContent).not.toContain("Reset and ask again");
  });

  it("resets the permission of its own page and opens System Settings again", async () => {
    await start();
    await timer.advance(STALE_MS);
    await click("Reset and ask again");
    expect(api.resets).toEqual(["accessibility"]);
    expect(api.guides).toBe(1);
    expect(root.textContent).toContain("Drag Jiuwen CUA from the guide into the list, then turn it on");
    expect(root.textContent).toContain("Waiting for Accessibility");
  });

  it("does not offer a reset on a page whose permission arrived as the wait ran out", async () => {
    await start();
    await timer.advance(STALE_MS - 1000);
    api.granted.accessibility = true;
    await timer.advance(1000);
    expect(root.textContent).toContain("Done");
    expect(root.textContent).not.toContain("Reset and ask again");
  });

  it("resets Screen Recording on its page", async () => {
    api.granted = { accessibility: true, screen: false };
    await start();
    await timer.advance(STALE_MS);
    await click("Reset and ask again");
    expect(api.resets).toEqual(["screen"]);
  });

  it("disables the reset button while the reset runs", async () => {
    let finish: () => void = () => {};
    api.resetPermission = () => new Promise<void>((resolve) => (finish = resolve));
    await start();
    await timer.advance(STALE_MS);
    await click("Reset and ask again");
    expect(button("Reset and ask again").disabled).toBe(true);
    finish();
    await flush();
    expect(button("Reset and ask again").disabled).toBe(false);
  });

  it("says why when the reset fails", async () => {
    api.failReset = true;
    await start();
    await timer.advance(STALE_MS);
    await click("Reset and ask again");
    expect(root.querySelector("[role=alert]")?.textContent).toContain("Failed to reset Accessibility");
    expect(api.guides).toBe(0);
  });

  it("still moves on after a reset once the permission is turned on", async () => {
    await start();
    await timer.advance(STALE_MS);
    await click("Reset and ask again");
    api.granted.accessibility = true;
    await timer.advance(1000);
    await timer.advance(600);
    expect(title()).toBe("Let Vayun see your screen");
  });

  it("stops checking once it has left the permission pages", async () => {
    api.granted = { ...ALL };
    api.keyFound = true;
    let checks = 0;
    const permissions = api.permissions;
    api.permissions = async () => (checks++, permissions());
    await start();
    const before = checks;
    await timer.advance(5000);
    expect(checks).toBe(before);
  });

  it("skips what is already in place", async () => {
    api.granted = { accessibility: true, screen: false };
    await start();
    expect(title()).toBe("Let Vayun see your screen");
    expect(root.textContent).toContain("Step 1 of 3");
  });

  it("skips the model when its key is already found, for example in the shell", async () => {
    api.granted = { ...ALL };
    api.keyFound = true;
    await start();
    expect(title()).toBe("You're set");
  });

  it("saves the pasted key and the model, then moves on", async () => {
    api.granted = { ...ALL };
    await start();
    root.querySelector("select")!.value = "openai";
    root.querySelector("select")!.dispatchEvent(new Event("change"));
    const model = [...root.querySelectorAll("label")].find((label) => label.textContent === "Model")!;
    model.querySelector("input")!.value = "some-model";
    root.querySelector<HTMLInputElement>("input[type=password]")!.value = "  sk-test  ";
    await click("Save and continue");
    expect(api.stored).toEqual([["OPENAI_API_KEY", "sk-test"]]);
    expect(api.inUse).toEqual({ provider: "openai", model: "some-model" });
    expect(title()).toBe("You're set");
  });

  it("offers the same providers as Settings", async () => {
    api.granted = { ...ALL };
    await start();
    const offered = [...root.querySelectorAll("option")].map((option) => option.value);
    expect(offered).toEqual(PROVIDER_LIST.map((provider) => provider.id));
  });

  it("stays on the page while no key is given, and names the model as missing when skipped", async () => {
    api.granted = { ...ALL };
    await start();
    await click("Save and continue");
    expect(title()).toBe("Choose your model");
    await click("Not now");
    expect(title()).toBe("Almost set");
    expect(root.textContent).toContain("until it has a model");
  });

  it("skips the model when the one in use needs no key", async () => {
    api.granted = { ...ALL };
    api.inUse = { provider: "ollama", model: "qwen3-vl" };
    await start();
    expect(title()).toBe("You're set");
  });

  it("asks for a custom server's address, and keeps it when Demo is chosen", async () => {
    api.granted = { ...ALL };
    api.inUse = { provider: "custom", model: "my-model" };
    api.keyFound = true;
    await start();
    expect(title()).toBe("Choose your model");
    api.customAddress = "https://my-server/v1";
    await start();
    expect(title()).toBe("You're set");
    api.inUse = { provider: "openai", model: "some-model" };
    api.keyFound = false;
    await start();
    await click("Use Demo");
    expect(api.customAddress).toBe("https://my-server/v1");
  });

  it("says why Demo could not be chosen", async () => {
    api.granted = { ...ALL };
    api.failSave = true;
    await start();
    await click("Use Demo");
    expect(root.textContent).toContain("The disk is full");
    expect(title()).toBe("Choose your model");
    expect(button("Use Demo").disabled).toBe(false);
  });

  it("shows the shortcut that opens the bar, and closes on Start", async () => {
    api.granted = { ...ALL };
    api.keyFound = true;
    await start();
    expect(root.textContent).toContain("⌥Space");
    await click("Start");
    expect(api.closed).toBe(true);
  });

  it("says what is still missing when a step was skipped", async () => {
    api.granted = { accessibility: true, screen: false };
    api.keyFound = true;
    await start();
    await click("Not now");
    expect(title()).toBe("Almost set");
    expect(root.textContent).toContain("Screen Recording");
    expect(root.textContent).toContain("Permissions and key");
  });

  it("explains when the agent is not set up yet", async () => {
    api.failCheck = true;
    await start();
    expect(root.textContent).toContain("scripts/start.sh");
  });

  it("offers Demo on the model page and needs no permissions or key after picking it", async () => {
    await start();
    await click("Not now");
    await click("Not now");
    expect(title()).toBe("Choose your model");
    expect(root.textContent).toContain("No model runs");
    expect(root.textContent).toContain("nothing is clicked");
    await click("Use Demo");
    expect(api.inUse).toEqual(DEMO_MODEL);
    expect(title()).toBe("You're set");
    expect(root.textContent).toContain("Demo");
    expect(root.textContent).not.toContain("can't act");
  });

  it("skips permissions and the model when Demo is already chosen", async () => {
    api.inUse = DEMO_MODEL;
    await start();
    expect(title()).toBe("You're set");
    expect(root.textContent).toContain("Demo");
  });

  it("asks only for the model on Windows", async () => {
    api.platform = () => "windows";
    await start();
    expect(title()).toBe("Choose your model");
    expect(root.textContent).toContain("Step 1 of 2");
  });
});

describe.each(["windows", "linux"] as const)("setup on %s", (platform) => {
  const state = (provider: string): string =>
    root.querySelector(`input[name=provider][value=${provider}]`)?.closest("label")?.querySelector(".hint")?.textContent ?? "";
  const pick = async (provider: string): Promise<void> => {
    root.querySelector<HTMLInputElement>(`input[name=provider][value=${provider}]`)!.click();
    await flush();
  };
  const key = (): HTMLInputElement => root.querySelector("input[type=password]") as HTMLInputElement;
  beforeEach(() => (api.platform = () => platform as "windows"));

  it("shows the model page and the instructions even when the key is found", async () => {
    api.keyFound = true;
    await start();
    expect(title()).toBe("Choose your model");
    await click("Save and continue");
    expect(title()).toBe("How it works");
    expect(api.stored).toEqual([]);
    expect(root.textContent).toContain("twice to stop it");
  });

  it("says where each key was found, and never asks for permissions", async () => {
    api.permissions = async () => Promise.reject(new Error("asked"));
    api.inEnvironment.add("OPENAI_API_KEY");
    await start();
    expect([state("openai"), state("anthropic"), state("ollama"), state("custom")]).toEqual([
      "From OPENAI_API_KEY", "No key", "No key needed", "Your own server",
    ]);
    api.keyFound = true;
    await start();
    expect([state("openai"), state("anthropic")]).toEqual(["From OPENAI_API_KEY", "Saved key"]);
  });

  it("replaces a saved key, and takes none where a variable would win over it", async () => {
    api.keyFound = true;
    api.inEnvironment.add("OPENAI_API_KEY");
    await start();
    await pick("openai");
    expect([key().disabled, key().placeholder]).toEqual([true, "Using OPENAI_API_KEY"]);
    await pick("openrouter");
    expect(key().disabled).toBe(false);
    key().value = "sk-new";
    await click("Save and continue");
    expect(api.stored).toEqual([["OPENROUTER_API_KEY", "sk-new"]]);
  });

  it("unfolds the other providers when one of them has its key", async () => {
    await start();
    const others = (): boolean => (root.querySelector("details") as HTMLDetailsElement).open;
    expect(others()).toBe(false);
    api.inEnvironment.add("GEMINI_API_KEY");
    await start();
    expect(others()).toBe(true);
  });

  it("finds a variable that was set while the app runs, and keeps the typed model", async () => {
    await start();
    const model = root.querySelector<HTMLInputElement>("input[type=text]:not([hidden])")!;
    expect(state("openrouter")).toBe("No key");
    const typed = [...root.querySelectorAll("label")].find((label) => label.textContent === "Model")!.querySelector("input")!;
    typed.value = "typed/model";
    api.setNow = ["OPENROUTER_API_KEY"];
    await click("Check again");
    await flush();
    expect(model.isConnected).toBe(true);
    expect([state("openrouter"), key().disabled, typed.value]).toEqual(["From OPENROUTER_API_KEY", true, "typed/model"]);
    await click("Not now");
    expect(title()).toBe("How it works");
  });

  it("keeps the list when the variables cannot be read again", async () => {
    api.recheckKeys = async () => Promise.reject(new Error("no answer"));
    await start();
    await click("Check again");
    await flush();
    expect([state("openrouter"), button("Check again").disabled]).toEqual(["No key", false]);
  });

  it("names a missing model, and goes back to it", async () => {
    await start();
    await click("Not now");
    expect(title()).toBe("Almost set");
    expect(root.textContent).toContain("Setup and keys");
    expect(root.textContent).toContain("until it has a model");
    await click("Back");
    expect(title()).toBe("Choose your model");
  });

  it("shows Demo before checking credentials and still offers a real model", async () => {
    api.inUse = DEMO_MODEL;
    let checks = 0;
    const check = api.keyStatus;
    api.keyStatus = (provider) => { checks++; return check(provider); };
    await start();
    expect(root.querySelector(".brand")?.textContent).toBe("Vayun");
    expect(root.querySelector(".brand img")?.getAttribute("src")).toBe("/brand/logo.svg");
    expect(root.textContent).toContain("The mic starts off");
    expect(root.textContent).toContain("Esc twice to stop");
    expect(checks).toBe(0);
    await click("Choose a model");
    expect(title()).toBe("Choose your model");
    await click("Not now");
    expect(root.textContent).toContain("Demo is on");
  });

  it("says that Linux has no Cloud voice, and only there", async () => {
    api.keyFound = true;
    api.voice = platform === "linux" ? null : new FakeVoiceSetup();
    await start();
    await click("Not now");
    if (platform === "windows") await click("Not now");
    expect(root.textContent?.includes("not available on Linux")).toBe(platform === "linux");
  });
});

describe("Streaming on the voice step", () => {
  let voice: FakeVoiceSetup;
  let kept: [string, boolean][];
  const pick = async (value: string): Promise<void> => {
    (root.querySelector(`input[value=${value}]`) as HTMLInputElement).click();
    await flush();
  };
  const open = async (on = false): Promise<void> => {
    api.streaming = { chosen: async () => on, choose: async (source, now) => void kept.push([source, now]) };
    await start();
    await click("Not now");
  };
  beforeEach(() => {
    kept = [];
    api.platform = () => "windows";
    api.keyFound = true;
    voice = api.voice = new FakeVoiceSetup();
    voice.missing = { missingBytes: 0, problem: null };
  });

  it("needs the Gemini key, says what Google gets, and keeps voice and tasks together", async () => {
    await open();
    expect(root.textContent).not.toContain("hears you and acts"); // voice and tasks have a session each
    await pick("streaming");
    expect(voice.asked).toEqual(["gemini"]);
    expect(root.textContent).toContain("window text and screenshots");
    expect(root.querySelector<HTMLElement>("select")?.hidden).toBe(true);
    expect(button("Save and continue").disabled).toBe(true);
    await click("Use this key");
    await click("Save and continue");
    expect(kept).toEqual([["gemini", true]]);
    expect(title()).toBe("How it works");
  });

  it("starts on Streaming when it is in use, and turns it off with another choice", async () => {
    await open(true);
    expect(root.querySelector<HTMLInputElement>("input[name=voice]:checked")?.value).toBe("streaming");
    await pick("dictation");
    await click("Save and continue");
    expect(kept).toEqual([["dictation", false]]);
  });

  it("is not offered where setup leaves it to Settings", async () => {
    api.streaming = null;
    await start();
    await click("Not now");
    expect(root.textContent).not.toContain("Streaming (experimental)");
  });
});

describe("the voice step", () => {
  const pick = async (value: string): Promise<void> => {
    (root.querySelector(`input[value=${value}]`) as HTMLInputElement).click();
    await flush();
  };
  const chosen = (): string | undefined => root.querySelector<HTMLInputElement>("input[name=voice]:checked")?.value;
  let voice: FakeVoiceSetup;
  beforeEach(() => {
    api.granted = { ...ALL };
    api.keyFound = true;
    voice = api.voice = new FakeVoiceSetup();
  });

  it("starts on dictation, with nothing to set up, looked for or billed", async () => {
    await start();
    expect(title()).toBe("Choose how you talk");
    expect([voice.asked, chosen()]).toEqual([[], "dictation"]);
    await click("Save and continue");
    expect([voice.source, title()]).toEqual(["dictation", "You're set"]);
  });

  it("offers typing where the computer has no dictation, and keeps cloud voice off", async () => {
    api.dictation = false;
    await start();
    expect(chosen()).toBe("dictation");
    expect(root.textContent).toContain("TypingThis computer has no dictation. Free.");
    expect(root.textContent).not.toContain("speech recognition");
    await click("Save and continue");
    expect([voice.source, title()]).toEqual(["dictation", "You're set"]);
  });

  it("offers cloud voice on a Mac for changing a task, without looking for a key first", async () => {
    await start();
    expect(root.textContent).toContain("Cloud voice (preview)Change a task while it runs. The provider bills you.");
    expect(voice.asked).toEqual([]);
  });

  it("offers cloud voice on Windows for talking, until the app says it can do more", async () => {
    api.platform = () => "windows";
    voice.windows = true;
    voice.keys["gemini"] = { state: "missing", variables: ["GEMINI_API_KEY"], demo: false, audioOnlyBlocked: false };
    const about = (): string => root.querySelector("input[value=cloud]")?.closest("label")?.textContent ?? "";
    await start();
    await click("Not now");
    expect(about()).toBe("Cloud voice (preview)Talk with a cloud model in the bar. The provider bills you.");
    voice.keys["gemini"] = { state: "missing", variables: ["GEMINI_API_KEY"], demo: false };
    const answer = voice.holdKey();
    await start();
    await click("Not now");
    expect(about()).toContain("Talk with a cloud model");
    answer();
    await flush();
    expect(about()).toBe("Cloud voice (preview)Change a task while it runs. The provider bills you.");
    expect(voice.source).toBe("dictation"); // asking chose nothing
  });

  it("keeps a cloud voice once its key and models are there", async () => {
    await start();
    await pick("cloud");
    expect(button("Save and continue").disabled).toBe(true);
    await click("Use this key");
    button("Download").click();
    voice.finish();
    await flush();
    expect(button("Save and continue").disabled).toBe(false);
    await click("Save and continue");
    expect([voice.source, title()]).toEqual(["gemini", "You're set"]);
  });

  it("waits for the checks before it keeps a cloud voice", async () => {
    const answer = voice.holdKey();
    voice.missing = { missingBytes: 0, problem: null };
    voice.keys["gemini"] = { state: "ready", variables: ["GEMINI_API_KEY"], demo: false };
    await start();
    await pick("cloud");
    expect(button("Save and continue").disabled).toBe(true);
    answer();
    await flush();
    expect(button("Save and continue").disabled).toBe(false);
  });

  it("does not put the kept voice over one picked before it was read", async () => {
    let read: (kept: "gemini") => void = () => {};
    voice.chosen = () => new Promise((done) => (read = done));
    await start();
    await pick("cloud");
    await pick("dictation");
    read("gemini");
    await flush();
    expect(chosen()).toBe("dictation");
  });

  it("comes after the permissions, and says who turns speech into text on each system", async () => {
    api.granted = { accessibility: false, screen: true };
    await start();
    api.granted = { ...ALL };
    await timer.advance(5000);
    expect(title()).toBe("Choose how you talk");
    expect(root.textContent).toContain("on this Mac");
    api.platform = () => "windows";
    await start();
    await click("Not now");
    expect(root.textContent).toContain("may send your audio");
  });

  it("keeps a choice once, however often the button is clicked", async () => {
    let kept = 0;
    voice.choose = () => new Promise(() => void kept++);
    await start();
    button("Save and continue").click();
    button("Save and continue").click();
    expect(kept).toBe(1);
  });

  it("checks the provider that is picked and says who gets the speech", async () => {
    await start();
    await pick("cloud");
    const list = root.querySelector("select") as HTMLSelectElement;
    list.value = "openai";
    list.dispatchEvent(new Event("change"));
    await flush();
    expect(voice.asked).toEqual(["gemini", "openai"]);
    expect(root.textContent).toContain("When you turn it on, your speech goes to OpenAI");
    list.value = "gemini";
    list.dispatchEvent(new Event("change"));
    expect(root.textContent).toContain("When you turn it on, your speech goes to Gemini");
  });

  it("can go back to dictation while something is missing", async () => {
    await start();
    await pick("cloud");
    await pick("dictation");
    expect(button("Save and continue").disabled).toBe(false);
  });

  it("changes nothing on Not now, and shows an earlier choice when opened again", async () => {
    voice.source = "openai";
    await start();
    expect([chosen(), (root.querySelector("select") as HTMLSelectElement).value]).toEqual(["cloud", "openai"]);
    await click("Not now");
    expect([voice.source, title()]).toEqual(["openai", "You're set"]);
  });

  it("says why a choice could not be kept, and stays", async () => {
    voice.refuse = "The disk is full";
    await start();
    await click("Save and continue");
    expect([title(), root.querySelector("[role=alert]")?.textContent]).toEqual(["Choose how you talk", "The disk is full"]);
    expect(button("Save and continue").disabled).toBe(false);
  });

  it("is left out after Demo is picked", async () => {
    api.keyFound = false;
    await start();
    await click("Use Demo");
    expect(title()).toBe("You're set");
  });
});
