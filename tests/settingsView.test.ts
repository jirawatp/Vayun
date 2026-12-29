import { beforeEach, describe, expect, it } from "vitest";
import { DEMO_MODEL } from "../src/core/modelRef";
import { defaultBindings, type Platform } from "../src/core/shortcuts";
import { PROVIDER_LIST } from "../src/core/providers";
import { decisionPicker } from "../src/settings/decisionPicker";
import { thai } from "../src/settings/settingsCopy";
import type { AppNotes, BrainId, BrainStatus, HistoryItem, KeyStatus, LocalModelStatus, Settings, SettingsApi, UpdateStatus } from "../src/settings/api";
import { createSettingsView, type SettingsView } from "../src/settings/settingsView";
import { FULL_REACH, TALK_ONLY, type VoiceReach } from "../src/ui/voiceReach";

new Date(0).toLocaleString(); // The first call loads the locale's data: on a slow Windows runner that is longer than a test may take.

const DEFAULTS: Settings = {
  model: { provider: "openrouter", model: "qwen/qwen4-35b-a3b" },
  customAddress: null,
  taskModel: "configured",
  appearance: "pill",
  showMascot: true,
  defaultView: "pill",
  mode: "act",
  micOn: true,
  confirmRisky: true,
  confirmAll: false,
  pauseOnInput: true,
  voiceApprovals: true,
  voiceSource: "dictation",
  voiceOn: null,
  voicePictures: {},
  earlyStart: false,
  language: "auto",
  backgroundInput: false,
  pixelsOnly: false,
  privateMode: false,
  privateApp: null,
  keepHistory: true,
  mcpEnabled: false,
  mcpApprovals: false,
  localDecisionModel: false,
  decisionProvider: "builtin",
  decisionModel: "",
  decisionAddress: "",
  decisionVision: false,
  shortcuts: {},
  showShortcutHints: true,
  checkUpdates: true, setupSeen: true,
};

class FakeApi implements SettingsApi {
  settings: Settings = structuredClone(DEFAULTS);
  saved: Settings[] = [];
  rejectWith: string | null = null;
  entries: HistoryItem[] = [];
  keyFound = true;
  async load() {
    return structuredClone(this.settings);
  }
  async save(settings: Settings) {
    if (this.rejectWith !== null) throw new Error(this.rejectWith);
    this.saved.push(settings);
    this.settings = structuredClone(settings);
  }
  async bindings() {
    return { ...defaultBindings("mac"), ...this.settings.shortcuts };
  }
  os: Platform = "mac";
  platform() {
    return this.os;
  }
  agentHere = false;
  native() {
    return this.agentHere;
  }
  async history() {
    return this.entries;
  }
  async clearHistory() {
    this.entries = [];
  }
  storedKeys: [string, string][] = [];
  async storeKey(variable: string, key: string) {
    this.storedKeys.push([variable, key]);
    this.keyFound = true;
  }
  decisionDestinations: [string, string][] = [];
  async decisionKeyStatus(provider: string, address: string) {
    return this.decisionDestinations.some(([p, a]) => p === provider && a === address);
  }
  async storeDecisionKey(provider: string, address: string, _key: string) {
    this.decisionDestinations.push([provider, address]);
  }
  testedDecisions: [string, string, boolean, string][] = [];
  async testDecisionKey(provider: string, address: string, pasted: string, model: string) {
    this.testedDecisions.push([provider, address, !!pasted, model]);
  }
  async keyStatus(provider: string) {
    const variable = PROVIDER_LIST.find((listed) => listed.id === provider)?.keyVariable ?? null;
    const source: KeyStatus["source"] = variable !== null && this.keyFound ? "keychain" : null;
    return { variable, found: variable === null || this.keyFound, source, addressFound: false };
  }
  brains: Record<BrainId, BrainStatus> | Error = {
    "qwen-omni": { available: true, missing: [], capUsd: 3 },
    "gemini-live": { available: true, missing: [], capUsd: 3 },
  };
  async brainStatus() {
    if (this.brains instanceof Error) throw this.brains;
    return structuredClone(this.brains);
  }
  /** Asked on Windows only, with the saved voice. */
  reach: () => Promise<VoiceReach> = async () => TALK_ONLY;
  reachAsked: (string | null)[] = [];
  voiceReach(source: Settings["voiceSource"]) {
    this.reachAsked.push(source);
    return this.reach();
  }
  update: UpdateStatus = { current: "0.1.0", available: null };
  opened = 0;
  openFails: string | null = null;
  async updateStatus() {
    return this.update;
  }
  async openUpdate() {
    if (this.openFails !== null) throw new Error(this.openFails);
    this.opened += 1;
  }
  notes: AppNotes = { neverSend: false, apps: [] };
  refuseNote: string | null = null;
  unreadableNotes: string | null = null;
  async appNotes() {
    if (this.unreadableNotes !== null) throw new Error(this.unreadableNotes);
    return structuredClone(this.notes);
  }
  async addAppNote(app: string, note: string) {
    if (this.refuseNote !== null) throw new Error(this.refuseNote);
    const entry = this.notes.apps.find((a) => a.app === app);
    if (entry === undefined) this.notes.apps.push({ app, notes: [note] });
    else entry.notes.push(note);
    return structuredClone(this.notes);
  }
  async removeAppNote(app: string, index: number) {
    const entry = this.notes.apps.find((a) => a.app === app);
    entry?.notes.splice(index, 1);
    this.notes.apps = this.notes.apps.filter((a) => a.notes.length > 0);
    return structuredClone(this.notes);
  }
  async setNeverSendNotes(on: boolean) {
    if (this.refuseNote !== null) throw new Error(this.refuseNote);
    this.notes.neverSend = on;
    return structuredClone(this.notes);
  }
  apps: string[] = ["Mail", "Notes"];
  appsError: Error | string | null = null;
  async runningApps() {
    if (this.appsError !== null) throw this.appsError;
    return this.apps;
  }
  localModel: LocalModelStatus | Error = { status: "ok", text: "Fast local model: on (locate and watch_and_click).", fix: null };
  async localModelStatus() {
    if (this.localModel instanceof Error) throw this.localModel;
    return this.localModel;
  }
  /** The login item as the system holds it; an Error when the system cannot be read. */
  loginItem: boolean | Error = false;
  loginItemRefusal: string | null = null;
  /** The system accepts a change without error and keeps the item as it was. */
  loginItemKeeps = false;
  loginItemSets: boolean[] = [];
  loginItemReads = 0;
  async startAtLogin() {
    this.loginItemReads += 1;
    if (this.loginItem instanceof Error) throw this.loginItem;
    return this.loginItem;
  }
  async setStartAtLogin(on: boolean) {
    this.loginItemSets.push(on);
    if (this.loginItemRefusal !== null) throw new Error(this.loginItemRefusal);
    if (!this.loginItemKeeps) this.loginItem = on;
  }
}

let root: HTMLElement;
let api: FakeApi;
let view: SettingsView;

const flush = () => new Promise((resolve) => setTimeout(resolve, 0));
const openWithVoice = async (pane: string, voice: boolean) => {
  view = await createSettingsView(root, api, pane, voice);
  await flush();
};
const open = (pane: string) => openWithVoice(pane, true);
const text = () => root.textContent ?? "";
const byLabel = <T extends HTMLElement>(label: string): T => {
  const found = [...root.querySelectorAll("label")].find((l) => l.textContent?.trim().startsWith(label));
  const control = found?.querySelector("input, select") ?? null;
  if (control === null) throw new Error(`no control labelled ${label}`);
  return control as T;
};
const button = (name: string): HTMLButtonElement => {
  const found = [...root.querySelectorAll("button")].find((b) => b.textContent?.trim() === name);
  if (found === undefined) throw new Error(`no button ${name}`);
  return found;
};
const change = (input: HTMLInputElement, value: string | boolean) => {
  if (typeof value === "boolean") input.checked = value;
  else input.value = value;
  input.dispatchEvent(new Event("change", { bubbles: true }));
};

beforeEach(() => {
  document.body.innerHTML = '<main id="root"></main>';
  root = document.getElementById("root") as HTMLElement;
  api = new FakeApi();
});

describe("navigation", () => {
  it("opens MCP for connected users without hijacking explicit links", async () => {
    api.settings.mcpEnabled = true;
    await open("start");
    expect(root.querySelector("h1")?.textContent).toBe("MCP connections");
    expect(text()).toContain("Claude Code");
    expect(text()).toContain("Cursor");
    expect(root.querySelector(".decision-picker")).toBeNull();
    await view.show("decision");
    expect(root.querySelector(".decision-picker")).not.toBeNull();
    await view.show("privacy");
    expect(root.querySelector(".decision-picker")).toBeNull();
    expect(byLabel("Private mode")).toBeTruthy();
    await view.show("models");
    expect(root.querySelector("h1")?.textContent).toBe("Models");
    expect(api.saved).toEqual([]);
  });

  it("searches in either language, supports Enter and Escape and never searches personal values", async () => {
    api.settings.decisionModel = "not-a-menu-term";
    await open("mcp");
    const input = root.querySelector<HTMLInputElement>("[type=search]")!;
    const search = (q: string) => { input.value = q; input.dispatchEvent(new Event("input")); };
    const results = () => [...root.querySelectorAll<HTMLElement>("nav button:not([hidden])")].map((b) => b.textContent);
    search(api.settings.decisionModel);
    expect(results()).toEqual([]);
    search("ทดสอบ คีย์");
    expect(results()).toEqual(["Decision model"]);
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
    await flush();
    expect(root.querySelector("h1")?.textContent).toBe("Decision model");
    expect(input.value).toBe("");
    search("claude");
    expect(results()).toEqual(["MCP connections"]);
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    expect(results()).toHaveLength(9);
    expect(api.saved).toEqual([]);
    expect(api.testedDecisions).toHaveLength(0);
  });

  it("keeps the menu language separate from the task, provider and draft key", async () => {
    api.settings.language = "th";
    try {
      await open("decision");
      expect(root.querySelector("h1")?.textContent).toBe("โมเดลช่วยตัดสินใจ");
      const menu = root.querySelector<HTMLSelectElement>("[name=settings-language]")!;
      menu.value = "en";
      menu.dispatchEvent(new Event("change"));
      await flush();
      expect(root.querySelector("h1")?.textContent).toBe("Decision model");
      await open("mcp");
      expect(root.querySelector("h1")?.textContent).toBe("MCP connections");
      expect(api.saved).toEqual([]);
      expect(api.storedKeys).toEqual([]);
      expect(api.settings.language).toBe("th");
    } finally {
      localStorage.removeItem("vayun.settings.language");
    }
  });

  it("never replaces a new pane with a prior slow load", async () => {
    let release!: (entries: HistoryItem[]) => void;
    api.history = () => new Promise((resolve) => { release = resolve; });
    await open("mcp");
    const loading = view.show("history");
    await view.show("decision");
    release([]);
    await loading;
    expect(root.querySelector("h1")?.textContent).toBe("Decision model");
    expect(root.querySelector(".history")).toBeNull();
  });

  it("keeps a model draft if the active menu item is selected again", async () => {
    await open("decision");
    const input = byLabel<HTMLInputElement>("Model ID");
    input.value = "my-model";
    button("Decision model").click();
    await flush();
    expect(byLabel("Model ID")).toBe(input);
    expect(input.value).toBe("my-model");
    expect(api.saved).toEqual([]);
  });

  it("does not change panes when a private-mode save completes late", async () => {
    await open("privacy");
    let release!: () => void;
    const held = new Promise<void>((resolve) => { release = resolve; });
    const save = api.save.bind(api);
    api.save = async (next) => { await held; await save(next); };
    change(byLabel("Private mode"), true);
    await view.show("shortcuts");
    release();
    await flush();
    expect(api.settings.privateMode).toBe(true);
    expect(root.querySelector("h1")?.textContent).toBe("Shortcuts");
  });

  it("lists every pane and marks the open one", async () => {
    await open("models");
    const items = [...root.querySelectorAll("nav button")].map((b) => b.textContent);
    expect(items).toEqual(["MCP connections", "Decision model", "Models", "Privacy and safety", "Appearance", "Shortcuts", "Notes for one app", "History", "Updates"]);
    expect(root.querySelector("nav [aria-current=page]")?.textContent).toBe("Models");
  });

  it("switches pane from the list", async () => {
    await open("models");
    button("History").click();
    await flush();
    expect(root.querySelector("h1")?.textContent).toBe("History");
  });

  it("lists the Background mode shortcut with the other modes", async () => {
    await open("shortcuts");
    expect(text()).toContain("Background mode");
  });

  it("shows a mode whose default key another shortcut took as not set", async () => {
    api.bindings = async () => ({ ...defaultBindings("mac"), history: "Cmd+4", modeGuide: "" });
    await open("shortcuts");
    expect(root.querySelector<HTMLButtonElement>('[data-action="modeGuide"]')?.textContent).toBe("Not set (its key is taken)");
  });

  it("can be told to show a pane", async () => {
    await open("models");
    await view.show("shortcuts");
    expect(root.querySelector("h1")?.textContent).toBe("Shortcuts");
  });

  it("falls back to Models for an unknown pane", async () => {
    await open("nonsense");
    expect(root.querySelector("h1")?.textContent).toBe("Models");
  });
});

describe("updates", () => {
  it("shows the running version when no newer release was found", async () => {
    await open("updates");
    expect(root.querySelector(".brand")?.textContent).toBe("Vayun");
    expect(text()).toContain("Vayun 0.1.0");
    expect(text()).not.toContain("Update available");
    expect(root.querySelector("[data-part=update] button")).toBeNull();
  });

  it("says a newer release is available and opens its download", async () => {
    api.update = { current: "0.1.0", available: { version: "v0.2.0", url: "https://github.com/x.dmg" } };
    await open("updates");
    expect(text()).toContain("Update available: v0.2.0");
    button("Download").click();
    await flush();
    expect(api.opened).toBe(1);
  });

  it("says when the download could not be opened", async () => {
    api.update = { current: "0.1.0", available: { version: "v0.2.0", url: "https://github.com/x.dmg" } };
    api.openFails = "could not open https://github.com/x.dmg";
    await open("updates");
    button("Download").click();
    await flush();
    expect(root.querySelector("[role=alert]")?.textContent).toBe("could not open https://github.com/x.dmg");
  });

  it("checks for updates until switched off", async () => {
    await open("updates");
    const input = byLabel<HTMLInputElement>("Check for updates");
    expect(input.checked).toBe(true);
    change(input, false);
    await flush();
    expect(api.saved.at(-1)?.checkUpdates).toBe(false);
  });
});

describe("models", () => {
  it("says whether the fast local model is on", async () => {
    await open("models");
    expect(root.querySelector("[data-part=local-model]")?.textContent).toBe("Fast local model: on (locate and watch_and_click).");
  });

  it("says why the fast local model is off and where to read how to turn it on", async () => {
    api.localModel = {
      status: "warn",
      text: "Fast local model: off: no local model backend: PyTorch is not installed (torch missing).",
      fix: "To turn on the fast local model, see https://github.com/jirawatp/Vayun/blob/vayun/preview/docs/local-model.md#with-the-installed-app",
    };
    await open("models");
    const line = root.querySelector("[data-part=local-model]");
    expect(line?.querySelector(".warn")?.textContent).toContain("PyTorch is not installed");
    expect(line?.textContent).toContain("#with-the-installed-app");
  });

  it("says when the fast local model could not be checked", async () => {
    api.localModel = new Error("the runtime did not start");
    await open("models");
    expect(root.querySelector("[data-part=local-model]")?.textContent).toBe("Fast local model: not checked (the runtime did not start)");
  });

  it("shows the model in use", async () => {
    await open("models");
    expect(byLabel<HTMLSelectElement>("Provider").value).toBe("openrouter");
    expect(byLabel<HTMLInputElement>("Model").value).toBe("qwen/qwen4-35b-a3b");
    expect(text()).toContain("OPENROUTER_API_KEY is set");
  });

  it("saves another provider's model and key, and keeps the other settings", async () => {
    api.keyFound = false;
    api.settings.keepHistory = false;
    await open("models");
    change(byLabel("Provider"), "deepseek");
    change(byLabel("Model"), "deepseek-chat");
    change(byLabel("API key"), "placeholder");
    button("Save").click();
    await flush();
    expect(api.storedKeys).toEqual([["DEEPSEEK_API_KEY", "placeholder"]]);
    expect(api.saved).toEqual([{ ...DEFAULTS, keepHistory: false, model: { provider: "deepseek", model: "deepseek-chat" } }]);
    expect(text()).toContain("Saved deepseek/deepseek-chat. It applies from the next task.");
    expect(text()).toContain("DEEPSEEK_API_KEY is set");
  });

  it("saves a custom server's address with its model", async () => {
    await open("models");
    change(byLabel("Provider"), "custom");
    change(byLabel("Address"), "http://localhost:8000/v1");
    change(byLabel("Model"), "my-model");
    button("Save").click();
    await flush();
    expect(api.saved).toEqual([{ ...DEFAULTS, model: { provider: "custom", model: "my-model" }, customAddress: "http://localhost:8000/v1" }]);
  });

  it("says why the model was not saved, and keeps the one in use for later changes", async () => {
    await open("models");
    api.rejectWith = "Could not save model";
    change(byLabel("Provider"), "openai");
    change(byLabel("Model"), "some-model");
    button("Save").click();
    await flush();
    expect(text()).toContain("Could not save model");
    expect(text()).not.toContain("Saved openai");
    api.rejectWith = null;
    await view.show("privacy");
    change(byLabel("Keep history"), false);
    await flush();
    expect(api.saved.at(-1)?.model).toEqual(DEFAULTS.model);
  });

  it("clears Saved once the person changes a field again", async () => {
    await open("models");
    button("Save").click();
    await flush();
    expect(text()).toContain("Saved openrouter/");
    byLabel("Model").dispatchEvent(new Event("input", { bubbles: true }));
    expect(text()).not.toContain("Saved openrouter/");
  });

  it("offers Demo and says no model runs and nothing is clicked", async () => {
    api.keyFound = false;
    await open("models");
    expect(text()).toContain("Demo");
    expect(text()).toContain("No model runs");
    expect(text()).toContain("nothing is clicked");
    button("Use Demo").click();
    await flush();
    expect(api.saved.at(-1)?.model).toEqual({ provider: "demo", model: "scripted" });
    expect(text()).toContain("Demo is on. Save a model to turn it off.");
    expect(button("Use Demo").disabled).toBe(true);
  });

  it("never says Demo is on while another model is saved, whichever button is pressed first", async () => {
    let answer: () => void = () => {};
    const check = api.keyStatus.bind(api);
    api.keyStatus = async (provider) => (await new Promise<void>((resolve) => (answer = resolve)), check(provider));
    await open("models");
    button("Save").click();
    button("Use Demo").click();
    await flush();
    answer();
    await flush();
    expect(api.saved.map((settings) => settings.model)).toEqual([DEFAULTS.model]);
    expect(root.querySelector("p[hidden]")?.textContent).toContain("Demo is on");

    let finish: () => void = () => {};
    const store = api.save.bind(api);
    api.save = async (settings) => (await new Promise<void>((resolve) => (finish = resolve)), store(settings));
    button("Use Demo").click();
    button("Save").click();
    finish();
    await flush();
    answer();
    finish();
    await flush();
    expect(api.saved.at(-1)?.model.provider).toBe("demo");
    expect(api.saved).toHaveLength(2);
  });

  it("still says why it refused a model after another setting on the page was saved", async () => {
    api.keyFound = false;
    await open("models");
    button("Save").click();
    await flush();
    change(root.querySelector("[data-part=task-model-qwen-omni] input") as HTMLInputElement, true);
    await flush();
    button("Save").click();
    await flush();
    expect(text()).toContain("Paste your OpenRouter key.");
  });

  it("does not say Demo is on when a save from before the page was reopened finishes last", async () => {
    let answer: () => void = () => {};
    const check = api.keyStatus.bind(api);
    api.keyStatus = async (provider) => (await new Promise<void>((resolve) => (answer = resolve)), check(provider));
    await open("models");
    button("Save").click();
    const answerFirst = answer;
    await view.show("models");
    button("Use Demo").click();
    await flush();
    answerFirst();
    await flush();
    expect(api.saved.map((settings) => settings.model.provider)).toEqual(["demo", "openrouter"]);
    expect(root.querySelector("p[hidden]")?.textContent).toContain("Demo is on");
  });

  it("can choose Demo after a failed try", async () => {
    await open("models");
    api.rejectWith = "The disk is full";
    button("Use Demo").click();
    await flush();
    expect(text()).toContain("The disk is full");
    api.rejectWith = null;
    button("Use Demo").click();
    await flush();
    expect(api.saved.at(-1)?.model.provider).toBe("demo");
  });

  it("keeps the model another window saved when a switch is changed here", async () => {
    await open("privacy");
    const model = { provider: "openai", model: "some-model" };
    view.update({ ...api.settings, model });
    change(byLabel("Keep history"), false);
    await flush();
    expect(api.saved.at(-1)).toEqual({ ...DEFAULTS, model, keepHistory: false });
  });

  it("clears an old failure once a model is saved", async () => {
    await open("models");
    api.rejectWith = "The disk is full";
    button("Use Demo").click();
    await flush();
    api.rejectWith = null;
    button("Save").click();
    await flush();
    expect(text()).toContain("Saved openrouter/");
    expect(text()).not.toContain("The disk is full");
  });

  it("stops saying Demo is on when another window saves a model", async () => {
    api.settings.model = { provider: "demo", model: "scripted" };
    await open("models");
    view.update({ ...api.settings, model: DEFAULTS.model });
    expect(root.querySelector("p[hidden]")?.textContent).toContain("Demo is on");
    expect(button("Use Demo").disabled).toBe(false);
  });

  it("turns Demo off when a model is saved", async () => {
    api.settings.model = { provider: "demo", model: "scripted" };
    await open("models");
    button("Save").click();
    await flush();
    expect(api.saved.at(-1)?.model).toEqual(DEFAULTS.model);
    expect(root.querySelector("p[hidden]")?.textContent).toContain("Demo is on");
    expect(button("Use Demo").disabled).toBe(false);
  });
});

describe("how tasks run", () => {
  const row = (value: string): HTMLElement => root.querySelector(`[data-part=task-model-${value}]`) as HTMLElement;
  const radio = (value: string): HTMLInputElement => row(value).querySelector("input[type=radio]") as HTMLInputElement;
  const hint = (value: string): string => row(value).querySelector(".hint")?.textContent ?? "";
  const key = (): HTMLInputElement => row("gemini-live").querySelector("input[type=password]") as HTMLInputElement;
  const note = (): string => root.querySelector("[data-part=task-model-note]")?.textContent ?? "";
  const picked = (): string[] =>
    [...root.querySelectorAll<HTMLInputElement>("input[name=taskModel]")].filter((r) => r.checked).map((r) => r.value);
  const pick = async (value: string): Promise<void> => {
    change(radio(value), true);
    await flush();
  };
  const without = (id: BrainId, missing: string[]): void => {
    api.brains = { ...(api.brains as Record<BrainId, BrainStatus>), [id]: { available: false, missing, capUsd: 3 } };
  };

  it("starts on the cloud model, above the model form, and says what Streaming sends and may spend", async () => {
    await open("models");
    expect(picked()).toEqual(["configured"]);
    expect(row("configured").textContent).toContain("Cloud model");
    expect(hint("configured")).toContain("Usually slower and more reliable.");
    expect(row("gemini-live").textContent).toContain("Experimental");
    expect(hint("gemini-live")).toContain("Faster, but it may get steps wrong.");
    expect(hint("gemini-live")).toContain("Google gets your request, window text and screenshots.");
    expect(hint("gemini-live")).toContain("$3.00");
    const form = root.querySelector(".model-picker") as HTMLElement;
    expect(row("gemini-live").compareDocumentPosition(form) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("does not call Streaming faster on Windows, where voice and tasks have a session each", async () => {
    api.os = "windows";
    await open("models");
    expect(hint("gemini-live")).toMatch(/^It may get steps wrong\. Voice and tasks have a session each\. Google gets/);
    without("gemini-live", ["GEMINI_API_KEY"]);
    await open("models");
    expect(hint("gemini-live")).toContain("session each. Needs a Gemini API key.");
    expect(hint("gemini-live")).not.toContain("Faster");
  });

  it("switches between all three, one at a time, and saves each pick", async () => {
    await open("models");
    for (const value of ["gemini-live", "configured", "qwen-omni", "gemini-live", "qwen-omni", "configured"]) {
      await pick(value);
      expect(api.saved.at(-1)?.taskModel).toBe(value);
      expect(picked()).toEqual([value]);
      expect(root.querySelector("[data-part=task-model-saved]")?.textContent).toContain("It applies from the next task.");
    }
    expect(api.saved).toHaveLength(6);
  });

  it("shows the saved pick when the page opens again, with Qwen Omni unfolded only when it is in use", async () => {
    const folded = (): boolean => !(row("qwen-omni").closest("details") as HTMLDetailsElement).open;
    api.settings = { ...api.settings, taskModel: "gemini-live" };
    await open("models");
    expect(picked()).toEqual(["gemini-live"]);
    expect(folded()).toBe(true);
    api.settings = { ...api.settings, taskModel: "qwen-omni" };
    await open("models");
    expect(picked()).toEqual(["qwen-omni"]);
    expect(folded()).toBe(false);
  });

  it("asks for a Gemini key right there, and can be picked once it is saved", async () => {
    without("gemini-live", ["GEMINI_API_KEY"]);
    await open("models");
    expect(radio("gemini-live").disabled).toBe(true);
    expect(hint("gemini-live")).toContain("Needs a Gemini API key");
    expect(key().closest<HTMLElement>("[data-part=task-model-key]")?.hidden).toBe(false);
    key().value = "  fake-gemini-key ";
    api.storeKey = async (variable, value) => {
      api.storedKeys.push([variable, value]);
      api.brains = { ...(api.brains as Record<BrainId, BrainStatus>), "gemini-live": { available: true, missing: [], capUsd: 3 } };
    };
    button("Save key").click();
    await flush();
    expect(api.storedKeys).toEqual([["GEMINI_API_KEY", "fake-gemini-key"]]);
    expect(key().value).toBe("");
    expect(key().closest<HTMLElement>("[data-part=task-model-key]")?.hidden).toBe(true);
    // The key alone switches nothing: the person still picks, and the cloud model stays as it was.
    expect(picked()).toEqual(["configured"]);
    expect(api.saved).toEqual([]);
    await pick("gemini-live");
    expect(api.saved.at(-1)).toEqual({ ...DEFAULTS, taskModel: "gemini-live" });
  });

  it("refuses an empty key, and says when the keychain does", async () => {
    without("gemini-live", ["GEMINI_API_KEY"]);
    await open("models");
    button("Save key").click();
    await flush();
    expect(text()).toContain("Paste your Gemini key.");
    api.storeKey = async () => {
      throw new Error("locked");
    };
    key().value = "fake-gemini-key";
    button("Save key").click();
    await flush();
    expect(text()).toContain("Could not confirm that GEMINI_API_KEY was saved.");
    expect(text()).not.toContain("Paste your Gemini key.");
    expect(radio("gemini-live").disabled).toBe(true);
  });

  it("stores a key once, however often Save key is clicked, and can be used again after a failure", async () => {
    without("gemini-live", ["GEMINI_API_KEY"]);
    await open("models");
    let fail: () => void = () => {};
    let asked = 0;
    api.storeKey = () => new Promise((_resolve, reject) => ((asked += 1), (fail = () => reject(new Error("locked")))));
    key().value = "fake-gemini-key";
    button("Save key").click();
    button("Save key").click();
    expect(asked).toBe(1);
    fail();
    await flush();
    button("Save key").click();
    expect(asked).toBe(2);
  });

  it("says what Qwen Omni sends and may spend, or the one variable it misses", async () => {
    await open("models");
    expect(hint("qwen-omni")).toContain("Alibaba Cloud Model Studio gets your request, window text and screenshots");
    expect(hint("qwen-omni")).toContain("$3.00");
    without("qwen-omni", ["DASHSCOPE_REGION"]);
    await open("models");
    expect(hint("qwen-omni")).toBe("Needs DASHSCOPE_REGION set in your shell.");
  });

  it("names the DashScope variables that Qwen Omni misses", async () => {
    without("qwen-omni", ["DASHSCOPE_REGION", "DASHSCOPE_WORKSPACE_ID"]);
    await open("models");
    expect(radio("qwen-omni").disabled).toBe(true);
    expect(radio("gemini-live").disabled).toBe(false);
    expect(hint("qwen-omni")).toBe("Needs DASHSCOPE_REGION, DASHSCOPE_WORKSPACE_ID set in your shell.");
  });

  it.each(["gemini-live", "qwen-omni"] as const)("runs the cloud model in Private mode, even after %s was picked", async (brain) => {
    api.settings = { ...api.settings, privateMode: true, taskModel: brain };
    without("gemini-live", ["GEMINI_API_KEY"]);
    await open("models");
    expect(picked()).toEqual(["configured"]);
    expect(radio("gemini-live").disabled && radio("qwen-omni").disabled).toBe(true);
    expect(hint(brain)).toContain("Off in Private mode");
    expect(hint(brain)).toContain("comes back when you turn Private mode off");
    expect(key().closest<HTMLElement>("[data-part=task-model-key]")?.hidden).toBe(true);
  });

  it("goes back to the mode in effect when the core refuses the pick", async () => {
    api.rejectWith = "Streaming is off in Private mode.";
    await open("models");
    await pick("gemini-live");
    expect(root.querySelector(".pane-body > [role=alert]")?.textContent).toBe("Streaming is off in Private mode.");
    expect(picked()).toEqual(["configured"]);
    expect(text()).not.toContain("It applies from the next task.");
  });

  it("offers neither when the check fails, and says so", async () => {
    api.brains = new Error("no answer");
    await open("models");
    expect(radio("gemini-live").disabled && radio("qwen-omni").disabled).toBe(true);
    expect(text()).toContain("Could not check Gemini Live and Qwen Omni. Try again.");
    expect(key().closest<HTMLElement>("[data-part=task-model-key]")?.hidden).toBe(true);
  });

  it("says how to talk to Streaming with the voice that is set up", async () => {
    await open("models");
    expect(note()).toBe("");
    for (const [voiceSource, said] of [
      ["gemini", "turn on Gemini"],
      [null, "turn on Gemini"],
      ["dictation", "turn on Gemini"],
      ["openai", "Your voice goes to OpenAI and your tasks to Google"],
    ] as const) {
      api.settings = { ...api.settings, taskModel: "gemini-live", voiceSource };
      await open("models");
      expect(note()).toContain(said);
    }
    expect(note()).toContain("one session for both");
  });

  it("promises no voice for Streaming on Windows before the app can do it, and one session for both never", async () => {
    api.os = "windows";
    api.settings = { ...api.settings, taskModel: "gemini-live", voiceSource: "gemini" };
    await open("models");
    expect(note()).toBe("Type a task now.");
    api.reach = async () => ({ tasks: true, early: false });
    await open("models");
    expect(note()).toContain("For voice, turn on Gemini");
    api.settings = { ...api.settings, voiceSource: "openai" };
    await open("models");
    expect(note()).toBe("Your voice goes to OpenAI and your tasks to Google.");
  });

  it("is not offered on Linux, whose package cannot connect to it, and asks for no key there", async () => {
    api.os = "linux";
    without("gemini-live", ["GEMINI_API_KEY"]);
    await open("models");
    expect(radio("gemini-live").disabled).toBe(true);
    expect(hint("gemini-live")).toBe("Not available on Linux yet.");
    expect(key().closest<HTMLElement>("[data-part=task-model-key]")?.hidden).toBe(true);
  });

  it("can be picked once its key is saved in the model form or by another window", async () => {
    const found = api.brains;
    without("gemini-live", ["GEMINI_API_KEY"]);
    const missing = api.brains;
    await open("models");
    const provider = byLabel<HTMLSelectElement>("Provider");
    provider.value = "google";
    provider.dispatchEvent(new Event("change", { bubbles: true }));
    await flush();
    byLabel<HTMLInputElement>("Model").value = "some-gemini";
    byLabel<HTMLInputElement>("API key").value = "fake-gemini-key";
    api.brains = found;
    button("Save").click();
    await flush();
    expect(radio("gemini-live").disabled).toBe(false);
    api.brains = missing;
    await open("models");
    expect(radio("gemini-live").disabled).toBe(true);
    api.brains = found;
    view.update({ ...api.settings, voiceSource: "gemini" });
    await flush();
    expect(radio("gemini-live").disabled).toBe(false);
  });

  it("follows what another window saves", async () => {
    const view = await createSettingsView(root, api, "models", true);
    view.update({ ...api.settings, taskModel: "gemini-live" });
    expect(picked()).toEqual(["gemini-live"]);
    view.update({ ...api.settings, taskModel: "gemini-live", privateMode: true });
    expect(picked()).toEqual(["configured"]);
  });

  it("calls a model that may run on this computer yours, also after the form saves another provider", async () => {
    api.settings = { ...api.settings, model: { provider: "ollama", model: "qwen3-vl" } };
    await open("models");
    expect(row("configured").textContent).toContain("Your model");
    expect(row("configured").textContent).not.toContain("Cloud model");
    view.update({ ...api.settings, model: DEFAULTS.model });
    expect(row("configured").textContent).toContain("Cloud model");
  });

  it("says that Demo plays its script in any mode", async () => {
    api.settings = { ...api.settings, model: { provider: "demo", model: "demo" }, taskModel: "gemini-live" };
    await open("models");
    expect(note()).toBe("Demo is on, so a scripted task plays in any mode.");
  });
});

describe("appearance", () => {
  it("opens the bar at the top of the screen, with the mascot beside it", async () => {
    await open("appearance");
    expect(byLabel<HTMLInputElement>("Show mascot").checked).toBe(true);
    expect(byLabel<HTMLInputElement>("Top of screen").checked).toBe(true);
    expect(byLabel<HTMLInputElement>("Under the menu bar icon").checked).toBe(false);
  });

  it("turns the mascot off and leaves the bar where it is", async () => {
    await open("appearance");
    change(byLabel("Show mascot"), false);
    await flush();
    expect(api.saved.at(-1)).toMatchObject({ showMascot: false, appearance: "pill" });
  });

  it("moves the bar and leaves the mascot on", async () => {
    await open("appearance");
    change(byLabel("Under the menu bar icon"), true);
    await flush();
    expect(api.saved.at(-1)).toMatchObject({ showMascot: true, appearance: "popover" });
  });

  it("says on Linux that the bar opens at the top either way", async () => {
    api.os = "linux";
    await open("appearance");
    expect(text()).toContain("On Linux the bar opens at the top of the screen either way.");
  });

  it("shows the current step unless you choose all steps, and says when that applies", async () => {
    await open("appearance");
    expect(byLabel<HTMLInputElement>("Current step").checked).toBe(true);
    expect(text()).toContain("Applies to the next task you send.");
    change(byLabel("All steps"), true);
    await flush();
    expect(api.saved.at(-1)?.defaultView).toBe("panel");
  });

  it("leaves My language on Automatic until you pick one, and saves a pick at once", async () => {
    await open("appearance");
    const select = byLabel<HTMLSelectElement>("My language");
    expect(select.value).toBe("auto");
    expect([...select.options].map((option) => option.textContent)).toEqual([
      "Automatic", "English", "ไทย", "中文（简体）", "日本語", "한국어", "Español", "Français", "Deutsch",
    ]);
    select.value = "zh-CN";
    select.dispatchEvent(new Event("change"));
    await flush();
    expect(api.saved.at(-1)?.language).toBe("zh-CN");
    select.value = "th";
    select.dispatchEvent(new Event("change"));
    await flush();
    expect(api.saved.at(-1)?.language).toBe("th");
  });

  it("shows the language still in effect when the core refuses the change", async () => {
    await open("appearance");
    api.rejectWith = "Could not save";
    const select = byLabel<HTMLSelectElement>("My language");
    select.value = "en";
    select.dispatchEvent(new Event("change"));
    await flush();
    expect(select.value).toBe("auto");
    expect(text()).toContain("Could not save");
  });

  it("turns the mic on when the bar opens unless switched off", async () => {
    await open("appearance");
    const box = byLabel<HTMLInputElement>("Microphone on when the bar opens");
    expect(box.checked).toBe(true);
    expect(box.disabled).toBe(false);
    expect(text()).toContain("You can always type instead.");
    change(box, false);
    await flush();
    expect(api.saved.at(-1)?.micOn).toBe(false);
  });

  it("greys out the mic switch, shown off, and says why when voice is not available", async () => {
    await openWithVoice("appearance", false);
    const box = byLabel<HTMLInputElement>("Microphone on when the bar opens");
    expect(box.disabled).toBe(true);
    expect(box.checked).toBe(false);
    expect(text()).toContain("Voice is not available here.");
    expect(text()).not.toContain("You can always type instead.");
    expect(api.saved).toEqual([]);
  });
});

describe("start at login", () => {
  const LABEL = "Start at login";
  const box = () => byLabel<HTMLInputElement>(LABEL);

  it("is off when the system has no login item", async () => {
    await open("appearance");
    expect(box().checked).toBe(false);
    expect(box().disabled).toBe(false);
    expect(text()).toContain("Opens Vayun when you sign in. The microphone stays off and no task starts.");
  });

  it("is on when the system has the login item", async () => {
    api.loginItem = true;
    await open("appearance");
    expect(box().checked).toBe(true);
  });

  it("adds the login item when switched on and shows what the system then says", async () => {
    await open("appearance");
    expect(api.loginItemReads).toBe(1);
    change(box(), true);
    await flush();
    expect(api.loginItemSets).toEqual([true]);
    expect(api.loginItemReads).toBe(2);
    expect(box().checked).toBe(true);
    expect(root.querySelector("[role=alert]")).toBeNull();
  });

  it("says so when the system accepts switching on but keeps the item off", async () => {
    api.loginItemKeeps = true;
    await open("appearance");
    change(box(), true);
    await flush();
    expect(api.loginItemSets).toEqual([true]);
    expect(box().checked).toBe(false);
    expect(root.querySelector("[role=alert]")?.textContent).toBe("The system did not change Start at login. It is still off.");
  });

  it("says so when the system accepts switching off but keeps the item on", async () => {
    api.loginItem = true;
    api.loginItemKeeps = true;
    await open("appearance");
    change(box(), false);
    await flush();
    expect(api.loginItemSets).toEqual([false]);
    expect(box().checked).toBe(true);
    expect(root.querySelector("[role=alert]")?.textContent).toBe("The system did not change Start at login. It is still on.");
  });

  it("ignores a second click until the system has answered the first", async () => {
    await open("appearance");
    // A click, not the change helper: a disabled checkbox ignores a click but not a dispatched event.
    box().click();
    box().click();
    await flush();
    expect(api.loginItemSets).toEqual([true]);
    expect(box().checked).toBe(true);
    expect(box().disabled).toBe(false);
    expect(root.querySelector("[role=alert]")).toBeNull();
  });

  it("clears an earlier refusal once a change works", async () => {
    api.loginItemRefusal = "Access is denied. (os error 5)";
    await open("appearance");
    change(box(), true);
    await flush();
    expect(root.querySelector("[role=alert]")).not.toBeNull();
    api.loginItemRefusal = null;
    change(box(), true);
    await flush();
    expect(box().checked).toBe(true);
    expect(root.querySelector("[role=alert]")).toBeNull();
  });

  it("removes the login item when switched off", async () => {
    api.loginItem = true;
    await open("appearance");
    change(box(), false);
    await flush();
    expect(api.loginItemSets).toEqual([false]);
    expect(box().checked).toBe(false);
  });

  it("shows the system's refusal and what the system still says", async () => {
    api.loginItemRefusal = "Access is denied. (os error 5)";
    await open("appearance");
    change(box(), true);
    await flush();
    expect(root.querySelector("[role=alert]")?.textContent).toBe("Access is denied. (os error 5)");
    expect(box().checked).toBe(false);
  });

  it("is greyed out with the reason when the system cannot be read, and the rest of the pane is there", async () => {
    api.loginItem = new Error("The system cannot find the path specified. (os error 3)");
    await open("appearance");
    expect(box().disabled).toBe(true);
    expect(box().checked).toBe(false);
    expect(text()).toContain("The system cannot find the path specified. (os error 3)");
    expect(byLabel<HTMLInputElement>("Top of screen").checked).toBe(true);
    expect(byLabel<HTMLInputElement>("Microphone on when the bar opens").checked).toBe(true);
  });

  it("shows off once the item is switched off outside the app and the pane is shown again", async () => {
    api.loginItem = true;
    await open("appearance");
    expect(box().checked).toBe(true);
    api.loginItem = false;
    await view.show("appearance");
    expect(box().checked).toBe(false);
  });

  it("saves no settings", async () => {
    await open("appearance");
    change(box(), true);
    await flush();
    change(box(), false);
    await flush();
    expect(api.loginItemSets).toEqual([true, false]);
    expect(api.saved).toEqual([]);
  });
});

describe("shortcuts", () => {
  const recorder = (action: string): HTMLButtonElement => {
    const found = root.querySelector<HTMLButtonElement>(`button[data-action=${action}]`);
    if (found === null) throw new Error(`no recorder for ${action}`);
    return found;
  };
  const press = (target: HTMLElement, code: string, mods: { meta?: boolean; ctrl?: boolean } = {}) =>
    target.dispatchEvent(new KeyboardEvent("keydown", { code, metaKey: mods.meta === true, ctrlKey: mods.ctrl === true, bubbles: true }));
  const record = async (action: string, code: string, mods: { meta?: boolean; ctrl?: boolean } = {}) => {
    recorder(action).click();
    press(recorder(action), code, mods);
    await flush();
  };

  it("lists each action with its keys as this system writes them", async () => {
    await open("shortcuts");
    expect(recorder("toggle").textContent).toBe("⌥Space");
    expect(recorder("pause").textContent).toBe("⌘P");
    expect(recorder("mic").closest(".shortcut-row")?.textContent).not.toContain("Voice is not available here.");
  });

  it("separates the keys that work anywhere from the ones that work in the panel", async () => {
    await open("shortcuts");
    const headings = [...root.querySelectorAll("h3")].map((h) => h.textContent);
    expect(headings).toEqual(["Anywhere", "In the panel"]);
  });

  it("says Esc twice stops, and that it cannot be changed", async () => {
    await open("shortcuts");
    expect(text()).toContain("Stop: Esc Esc");
  });

  it("records the next keys pressed and saves them", async () => {
    await open("shortcuts");
    recorder("pause").click();
    expect(recorder("pause").textContent).toBe("Press keys…");
    press(recorder("pause"), "KeyK", { meta: true });
    await flush();
    expect(api.saved.at(-1)?.shortcuts).toEqual({ pause: "Cmd+K" });
    expect(recorder("pause").textContent).toBe("⌘K");
  });

  it("waits while only a modifier is down", async () => {
    await open("shortcuts");
    await record("pause", "MetaLeft", { meta: true });
    expect(api.saved).toEqual([]);
    expect(recorder("pause").textContent).toBe("Press keys…");
  });

  it("cancels on Esc and keeps the keys it had", async () => {
    await open("shortcuts");
    await record("pause", "Escape");
    expect(api.saved).toEqual([]);
    expect(recorder("pause").textContent).toBe("⌘P");
  });

  it("shows why a change was refused", async () => {
    await open("shortcuts");
    await record("mic", "KeyP", { meta: true });
    expect(root.querySelector("[role=alert]")?.textContent).toBe("⌘P is used by Pause or resume and Microphone");
    expect(api.saved).toEqual([]);
    expect(recorder("mic").textContent).toBe("⌘D");
  });

  it("refuses an open shortcut without a modifier, which would take that key from every app", async () => {
    await open("shortcuts");
    await record("toggle", "KeyK");
    expect(root.querySelector("[role=alert]")?.textContent).toBe("The open shortcut needs Ctrl, ⌥, ⇧ or ⌘ with the key.");
    expect(api.saved).toEqual([]);
  });

  it("ignores keys pressed before the shortcut is clicked", async () => {
    await open("shortcuts");
    press(recorder("pause"), "KeyK", { meta: true });
    await flush();
    expect(api.saved).toEqual([]);
  });

  it("stops recording once a shortcut is cancelled", async () => {
    await open("shortcuts");
    await record("pause", "Escape");
    press(recorder("pause"), "KeyK", { meta: true });
    await flush();
    expect(api.saved).toEqual([]);
  });

  it("lets a panel shortcut be a single key, since it works only in the panel", async () => {
    await open("shortcuts");
    await record("pause", "KeyK");
    expect(api.saved.at(-1)?.shortcuts).toEqual({ pause: "K" });
  });

  it("puts a changed shortcut back to its default", async () => {
    api.settings.shortcuts = { pause: "Cmd+K" };
    await open("shortcuts");
    button("Reset").click();
    await flush();
    expect(api.saved.at(-1)?.shortcuts).toEqual({});
    expect(recorder("pause").textContent).toBe("⌘P");
  });

  it("offers Reset only for a changed shortcut", async () => {
    await open("shortcuts");
    expect([...root.querySelectorAll("button")].some((b) => b.textContent === "Reset")).toBe(false);
  });

  it("keeps the Microphone shortcut usable and says why voice is missing when voice is not available", async () => {
    await openWithVoice("shortcuts", false);
    expect(recorder("mic").disabled).toBe(false);
    expect(recorder("mic").closest(".shortcut-row")?.textContent).toContain("Voice is not available here.");
    expect(recorder("pause").closest(".shortcut-row")?.textContent).not.toContain("Voice is not available here.");
  });

  it("puts a changed Microphone shortcut back to its default when voice is not available", async () => {
    api.settings.shortcuts = { mic: "Cmd+K" };
    await openWithVoice("shortcuts", false);
    expect(recorder("mic").textContent).toBe("⌘K");
    button("Reset").click();
    await flush();
    expect(api.saved.at(-1)?.shortcuts).toEqual({});
    expect(recorder("mic").textContent).toBe("⌘D");
  });

  it("frees the Microphone key for another shortcut once the mic is moved when voice is not available", async () => {
    await openWithVoice("shortcuts", false);
    await record("pause", "KeyD", { meta: true });
    expect(root.querySelector("[role=alert]")?.textContent).toBe("⌘D is used by Pause or resume and Microphone");
    expect(api.saved).toEqual([]);
    await record("mic", "KeyJ", { meta: true });
    await record("pause", "KeyD", { meta: true });
    expect(root.querySelector("[role=alert]")).toBeNull();
    expect(api.saved.at(-1)?.shortcuts).toEqual({ mic: "Cmd+J", pause: "Cmd+D" });
  });

  it("shows shortcuts on the overlay's buttons until switched off", async () => {
    await open("shortcuts");
    const box = byLabel<HTMLInputElement>("Show shortcuts on buttons");
    expect(box.checked).toBe(true);
    change(box, false);
    await flush();
    expect(api.saved.at(-1)?.showShortcutHints).toBe(false);
  });
});

describe("privacy and safety", () => {
  it("saves rapid input changes in order without undoing the previous switch", async () => {
    await open("privacy");
    const save = api.save.bind(api);
    let release!: () => void;
    const blocked = new Promise<void>((resolve) => { release = resolve; });
    api.save = async (next) => {
      if (next.confirmAll && next.confirmRisky) await blocked;
      await save(next);
    };
    change(byLabel("Ask before every click or keystroke"), true);
    change(byLabel("Ask before sending, deleting or paying"), false);
    change(byLabel("Pause when I use the mouse or keyboard"), false);
    await flush();
    release();
    await flush();
    expect(api.saved.map(({ confirmAll, confirmRisky, pauseOnInput }) => [confirmAll, confirmRisky, pauseOnInput])).toEqual([
      [true, true, true], [true, false, true], [true, false, false],
    ]);
  });

  it("restores an unsaved checkbox and shows the error when the next switch succeeds", async () => {
    await open("privacy");
    const save = api.save.bind(api);
    api.save = async (next) => {
      if (next.confirmAll) throw new Error("Could not save this change");
      await save(next);
    };
    const every = byLabel<HTMLInputElement>("Ask before every click or keystroke");
    change(every, true);
    change(byLabel("Pause when I use the mouse or keyboard"), false);
    await flush();
    expect(every.checked).toBe(false);
    expect(api.settings).toMatchObject({ confirmAll: false, pauseOnInput: false });
    expect(root.querySelector("[role=alert]")?.textContent).toBe("Could not save this change");
  });

  it("keeps an input change saved before a live delivery failure", async () => {
    await open("privacy");
    const save = api.save.bind(api);
    api.save = async (next) => {
      await save(next);
      if (next.pauseOnInput) throw new Error("The running agent did not receive the changes");
    };
    const every = byLabel<HTMLInputElement>("Ask before every click or keystroke");
    change(every, true);
    change(byLabel("Pause when I use the mouse or keyboard"), false);
    await flush();
    expect(every.checked).toBe(true);
    expect(api.settings).toMatchObject({ confirmAll: true, pauseOnInput: false });
    expect(root.querySelector("[role=alert]")?.textContent).toContain("did not receive");
  });

  it("asks before risky steps by default", async () => {
    await open("privacy");
    expect(byLabel<HTMLInputElement>("Ask before sending, deleting or paying").checked).toBe(true);
  });

  it("asks before every step only when chosen", async () => {
    await open("privacy");
    const every = byLabel<HTMLInputElement>("Ask before every click or keystroke");
    expect(every.checked).toBe(false);
    change(every, true);
    await flush();
    expect(api.saved.at(-1)).toMatchObject({ confirmAll: true });
  });

  describe("in the Windows app that asks before every step", () => {
    const labels = ["Ask before sending, deleting or paying", "Ask before every click or keystroke"];
    beforeEach(() => {
      api.os = "windows";
      api.agentHere = true;
      Object.assign(api.settings, { confirmAll: false, confirmRisky: false });
    });

    it.each(labels)("shows “%s” on and fixed, and keeps what was saved", async (label) => {
      await open("privacy");
      const box = byLabel<HTMLInputElement>(label);
      expect([box.checked, box.disabled]).toEqual([true, true]);
      expect(root.querySelector("[data-part=always-asks]")?.textContent).toContain("asks before every step");
      expect(text()).not.toContain("may miss a risk");
      change(byLabel("Pause when I use the mouse or keyboard"), false);
      await flush();
      expect(api.saved).toEqual([{ ...api.settings, confirmAll: false, confirmRisky: false, pauseOnInput: false }]);
    });

    it.each(labels)("leaves “%s” to the person in the Demo", async (label) => {
      api.settings.model = { ...DEMO_MODEL };
      await open("privacy");
      const box = byLabel<HTMLInputElement>(label);
      expect([box.checked, box.disabled]).toEqual([false, false]);
      expect(root.querySelector("[data-part=always-asks]")).toBeNull();
      change(box, true);
      await flush();
      expect(api.saved).toHaveLength(1);
    });
  });

  it("pauses for your own mouse and keyboard unless turned off", async () => {
    await open("privacy");
    const pause = byLabel<HTMLInputElement>("Pause when I use the mouse or keyboard");
    expect(pause.closest("label")?.textContent).toContain("Act mode only");
    expect(pause.checked).toBe(true);
    change(pause, false);
    await flush();
    expect(api.saved.at(-1)).toMatchObject({ pauseOnInput: false });
  });

  it("has no background switch: Background is a mode in the overlay", async () => {
    await open("privacy");
    expect(() => byLabel("Work in the background")).toThrow();
    expect(root.textContent).not.toContain("Work in the background");
  });

  it("explains voice confirmation, mishearing and speaker limitations before opt-out", async () => {
    await open("privacy");
    const voice = byLabel<HTMLInputElement>("Approve confirmations by voice");
    expect(voice.checked).toBe(true);
    expect(root.textContent).toContain("“Okay” and “好的” leave the question open");
    expect(root.textContent).toContain("Voice can mishear you and cannot identify speakers");
    expect(root.textContent).toContain("A question with a picture or a longer text must be read in the panel first");
    change(voice, false);
    await flush();
    expect(api.saved.at(-1)).toMatchObject({ voiceApprovals: false });
  });

  it("starts spoken tasks after the sentence unless early start is turned on, and says what can go wrong", async () => {
    await open("privacy");
    const early = byLabel<HTMLInputElement>("Start while I am still speaking (experimental)");
    expect(early.checked).toBe(false);
    expect(early.closest("label")?.textContent).toContain("can act on half-heard words");
    expect(early.closest("label")?.textContent).toContain("If cloud voice was on, turn it on again");
    change(early, true);
    await flush();
    expect(api.saved.at(-1)).toEqual({ ...DEFAULTS, earlyStart: true });
    await view.show("privacy");
    change(byLabel("Start while I am still speaking (experimental)"), false);
    await flush();
    expect(api.saved.at(-1)).toEqual(DEFAULTS);
  });

  describe("what may be done by voice, on Windows", () => {
    const APPROVE = "Approve confirmations by voice";
    const EARLY = "Start while I am still speaking (experimental)";
    const row = (label: string): HTMLElement => byLabel(label).closest("label") as HTMLElement;
    const heading = (): boolean => !(row(APPROVE).closest("section") as HTMLElement).hidden;
    const shown = (): string[] => [APPROVE, EARLY].filter((label) => !row(label).hidden && heading());
    beforeEach(() => {
      api.os = "windows";
      api.settings = { ...DEFAULTS, voiceApprovals: false, voiceSource: "qwen" };
    });

    it("offers neither switch, nor their heading, where nothing is promised or the app cannot say", async () => {
      await open("privacy");
      expect(shown()).toEqual([]);
      expect(heading()).toBe(false);
      expect(api.reachAsked).toEqual(["qwen"]);
      api.reach = async () => { throw new Error("no answer"); };
      await open("privacy");
      expect(shown()).toEqual([]);
    });

    it("shows the rest of the page while the answer is out", async () => {
      let answer: (reach: VoiceReach) => void = () => {};
      api.reach = () => new Promise((done) => (answer = done));
      await open("privacy");
      expect(byLabel<HTMLInputElement>("Ask before every click or keystroke").disabled).toBe(false);
      expect(shown()).toEqual([]);
      answer({ tasks: true, early: false });
      await flush();
      expect(shown()).toEqual([APPROVE]);
      expect(row(APPROVE).textContent).toContain("must be read in the panel first");
    });

    it("offers both once the build can do both", async () => {
      api.reach = async () => FULL_REACH;
      await open("privacy");
      expect(shown()).toEqual([APPROVE, EARLY]);
      expect(row(EARLY).textContent).toContain("ready from half-heard words");
      expect(row(EARLY).textContent).toContain("Your task model gets nothing before you finish the sentence");
      expect(row(EARLY).textContent).toContain("If cloud voice was on, turn it on again");
    });

    it("keeps the warning of early starting where it is on and the app has not said that it does nothing", async () => {
      api.settings = { ...api.settings, earlyStart: true };
      api.reach = async () => ({ tasks: true, early: false });
      await open("privacy");
      expect(shown()).toEqual([APPROVE, EARLY]);
      expect(row(EARLY).textContent).toContain("half-heard");
    });

    it("keeps one that is on, says that it does nothing, and lets it be turned off", async () => {
      api.settings = { ...api.settings, voiceApprovals: true };
      await open("privacy");
      expect(shown()).toEqual([APPROVE]);
      expect(row(APPROVE).textContent).toContain("Cloud voice cannot do this on this computer now");
      expect(row(APPROVE).textContent).not.toContain("to approve");
      change(byLabel(APPROVE), false);
      await flush();
      expect(api.saved.at(-1)).toMatchObject({ voiceApprovals: false });
    });
  });

  it.each(["mac", "linux"] as const)("offers what may be done by voice on %s without asking the app", async (platform) => {
    api.os = platform;
    await open("privacy");
    expect(byLabel("Approve confirmations by voice").closest("label")?.hidden).toBe(false);
    expect(byLabel("Start while I am still speaking (experimental)").closest("label")?.hidden).toBe(false);
    await view.show("models");
    expect(api.reachAsked).toEqual([]);
  });

  it("says in Thai what must be read before a spoken yes", async () => {
    localStorage.setItem("vayun.settings.language", "th");
    try {
      await open("privacy");
      expect(text()).toContain("คำถามที่มีภาพหรือข้อความยาวต้องอ่านในแผงก่อน");
      api.os = "windows";
      await open("privacy");
      expect(byLabel("ยืนยันด้วยเสียง").closest("label")?.textContent).toContain("ตอนนี้เสียงบนคลาวด์ยังทำแบบนี้ในเครื่องนี้ไม่ได้");
    } finally {
      localStorage.removeItem("vayun.settings.language");
    }
  });

  it("lets Windows users opt into background input independently of pausing for their own input", async () => {
    api.os = "windows";
    await open("privacy");
    const box = byLabel<HTMLInputElement>("Send input directly to controls (Windows)");
    expect(box.checked).toBe(false);
    change(box, true);
    await flush();
    expect(api.saved.at(-1)).toEqual({ ...DEFAULTS, backgroundInput: true });
    await view.show("privacy");
    expect(byLabel<HTMLInputElement>("Send input directly to controls (Windows)").checked).toBe(true);
  });

  it("offers visible pixels only on Windows, off at first, and says what stops working", async () => {
    api.os = "windows";
    await open("privacy");
    const box = byLabel<HTMLInputElement>("Visible pixels only (Windows)");
    expect(box.checked).toBe(false);
    const hint = box.closest("label")?.textContent;
    for (const lost of ["Background mode", "direct input to controls", "button names", "pasting", "password field", "running task"])
      expect(hint).toContain(lost);
    change(box, true);
    await flush();
    expect(api.saved.at(-1)).toEqual({ ...DEFAULTS, pixelsOnly: true });
    await view.show("privacy");
    change(byLabel("Visible pixels only (Windows)"), false);
    await flush();
    expect(api.saved.at(-1)).toEqual(DEFAULTS);
  });

  it("shows why a build cannot keep to visible pixels and puts the switch back", async () => {
    api.os = "windows";
    api.rejectWith = "“Visible pixels only” needs the Windows app without Python.";
    await open("privacy");
    const box = byLabel<HTMLInputElement>("Visible pixels only (Windows)");
    change(box, true);
    await flush();
    expect(box.checked).toBe(false);
    expect(text()).toContain("needs the Windows app without Python");
  });

  it.each(["mac", "linux"] as const)("hides background input and visible pixels only on %s", async (platform) => {
    api.os = platform;
    await open("privacy");
    expect(text()).not.toContain("Send input directly to controls (Windows)");
    expect(text()).not.toContain("Visible pixels only");
  });

  it("says that spotting risky steps is best effort", async () => {
    await open("privacy");
    expect(root.textContent).toContain("best effort");
  });

  it("saves each switch at once", async () => {
    await open("privacy");
    change(byLabel("Private mode"), true);
    await flush();
    await view.show("mcp");
    change(byLabel("Let other agents use Vayun (MCP)"), true);
    await flush();
    expect(api.saved.at(-1)).toMatchObject({ privateMode: true, mcpEnabled: true });
  });

  it("lets a trusted client ask first without changing which actions require approval", async () => {
    await open("mcp");
    const host = byLabel<HTMLInputElement>("Ask in my MCP client first");
    expect(host.checked).toBe(false);
    expect(host.closest("label")?.textContent).toContain("Codex");
    change(host, true);
    await flush();
    expect(api.saved.at(-1)).toEqual({ ...DEFAULTS, mcpApprovals: true });
    await view.show("mcp");
    expect(byLabel<HTMLInputElement>("Ask in my MCP client first").checked).toBe(true);
  });

  it("turns local status checks on and off independently of the planner and permissions", async () => {
    await open("decision");
    const control = () => byLabel<HTMLInputElement>("Use the saved model for MCP plans");
    expect(control().checked).toBe(false);
    expect(control().closest("label")?.textContent).toContain("English and Thai");
    await view.show("mcp");
    change(byLabel("Let other agents use Vayun (MCP)"), true);
    change(byLabel("Ask in my MCP client first"), true);
    await view.show("decision");
    change(control(), true);
    await flush();
    const base = { ...DEFAULTS, mcpEnabled: true, mcpApprovals: true };
    expect(api.saved.at(-1)).toEqual({ ...base, localDecisionModel: true });
    await view.show("decision");
    expect(control().checked).toBe(true);
    change(control(), false);
    await flush();
    expect(api.saved.at(-1)).toEqual(base);
  });
});

describe("MCP decision model", () => {
  const provider = () => byLabel<HTMLSelectElement>("Provider");
  const model = () => byLabel<HTMLInputElement>("Model ID");
  const address = () => byLabel<HTMLInputElement>("Base URL");
  const key = () => byLabel<HTMLInputElement>("API key");
  const enabled = () => byLabel<HTMLInputElement>("Use the saved model for MCP plans");
  const consent = () => byLabel<HTMLInputElement>("Share status messages with");
  const vision = () => byLabel<HTMLInputElement>("Allow window screenshots for action choices");
  const revoke = () => button("Turn off screenshots now");
  const testKey = () => button("Test API key");
  const select = (id: string) => {
    provider().value = id;
    provider().dispatchEvent(new Event("change"));
  };
  const apply = async () => {
    button("Apply model").click();
    await flush();
  };

  it("shows the model groups, sharing choices and test result in Thai without translating the model or URL", async () => {
    root.append(decisionPicker({
      t: thai, api, settings: () => api.settings,
      toggle: (label, hint) => {
        const row = document.createElement("label");
        row.textContent = label + hint;
        return row;
      },
      apply: async () => true,
    }));
    expect([...root.querySelectorAll(".settings-group h2")].map((h) => h.textContent)).toEqual(["โมเดลที่บันทึกไว้", "เลือกโมเดล"]);
    expect(text()).toContain("ใช้โมเดลนี้กับแผนงานผ่าน MCP");
    const source = byLabel<HTMLSelectElement>("ผู้ให้บริการ");
    source.value = "openai-decisions";
    source.dispatchEvent(new Event("change"));
    expect(byLabel<HTMLInputElement>("รหัสโมเดล").value).toBe("gpt-6-luna");
    expect(byLabel<HTMLInputElement>("คีย์ API").type).toBe("password");
    const notice = root.querySelector("#key-test-info")?.textContent;
    expect(notice).toContain("https://api.openai.com/v1/decisions");
    expect(notice).toContain("ไม่ส่งภาพหรือข้อมูลงาน");
    expect(notice).toContain("อาจมีค่าบริการ API");
    button("ทดสอบคีย์ API").click();
    await flush();
    expect(api.testedDecisions).toEqual([["openai-decisions", "", false, "gpt-6-luna"]]);
    expect(text()).toContain("ทดสอบ Decisions API ผ่าน");
    expect(byLabel<HTMLInputElement>("อนุญาตให้ส่งข้อความสถานะ").checked).toBe(false);
    expect(byLabel<HTMLInputElement>("ให้โมเดลดูภาพหน้าต่าง").checked).toBe(false);
    expect(api.saved).toEqual([]);
  });

  it("offers only supported models and explains when status checks can run", async () => {
    await open("decision");
    expect([...provider().options].map((option) => option.value)).toEqual([
      "builtin", "ollama", "lmstudio", "openai-decisions", "openai", "google", "deepseek", "openrouter", "custom",
    ]);
    expect(provider().value).toBe("builtin");
    expect(text()).toContain("checks status using text only");
    expect(text()).toContain("It pauses in Private mode.");
    expect(key().closest("label")?.hidden).toBe(true);
    expect(model().closest("label")?.hidden).toBe(true);
    expect(button("Apply model").hidden).toBe(true);
    expect(vision().closest("label")?.hidden).toBe(true);
    expect(vision().checked).toBe(false);
    expect(revoke().hidden).toBe(true);
    expect(api.saved).toEqual([]);
  });

  it("suggests Luna for Decisions and preserves the editable model ID on apply and reselect", async () => {
    Object.assign(api.settings, { decisionProvider: "openai", decisionModel: "chosen", decisionVision: true });
    api.decisionDestinations.push(["openai-decisions", ""]);
    await open("decision");
    expect([...provider().options].map((option) => option.text).filter((name) => name.startsWith("OpenAI")))
      .toEqual(["OpenAI · Decisions", "OpenAI · Chat Completions"]);
    expect(provider().value).toBe("openai");
    expect(model().value).toBe("chosen");
    expect(model().readOnly).toBe(false);
    select("openai-decisions");
    expect(model().value).toBe("gpt-6-luna");
    expect(model().readOnly).toBe(false);
    expect(consent().checked).toBe(false);
    expect(vision().checked).toBe(false);
    expect(api.saved).toEqual([]);
    change(model(), "another-model");
    change(consent(), true);
    await apply();
    expect(api.settings).toEqual({ ...DEFAULTS, decisionProvider: "openai-decisions", decisionModel: "another-model" });
    expect(api.testedDecisions).toEqual([]);
    select("openai");
    expect(model().readOnly).toBe(false);
    select("openai-decisions");
    expect(model().value).toBe("another-model");
  });

  it("warns about costs and tests the draft Decisions model once per click without changing permissions", async () => {
    api.settings.privateMode = true;
    await open("decision");
    select("openai-decisions");
    const notice = () => root.querySelector("#key-test-info")?.textContent;
    expect(notice()).toContain("https://api.openai.com/v1/decisions");
    expect(notice()).toContain("API charges may apply");
    expect(notice()).toContain("No screenshots or task data");
    const pasted = crypto.randomUUID();
    change(key(), pasted);
    expect(api.testedDecisions).toEqual([]);
    testKey().click();
    await flush();
    expect(text()).toContain("Decisions API test passed");
    expect(text()).not.toContain("Access to run the selected model is still unverified");
    expect(text().includes(pasted)).toBe(false);
    expect(key().value === pasted).toBe(true);
    change(model(), "  edited-model  ");
    expect(text()).not.toContain("Decisions API test passed");
    testKey().click();
    await flush();
    expect(text()).toContain("Decisions API test passed");
    change(key(), "");
    expect(text()).not.toContain("Decisions API test passed");
    testKey().click();
    await flush();
    expect(api.testedDecisions).toEqual([
      ["openai-decisions", "", true, "gpt-6-luna"],
      ["openai-decisions", "", true, "edited-model"],
      ["openai-decisions", "", false, "edited-model"],
    ]);
    expect(api.decisionDestinations).toEqual([]);
    expect(api.saved).toEqual([]);
    expect(consent().checked).toBe(false);
    expect(vision().checked).toBe(false);
    expect(enabled().checked).toBe(false);
    expect(api.settings.privateMode).toBe(true);
  });

  it("rejects malformed Decisions model IDs before a test or a save", async () => {
    await open("decision");
    select("openai-decisions");
    change(consent(), true);
    for (const invalid of ["", "invalid name", "https://example.test", "a".repeat(129)]) {
      change(model(), invalid);
      testKey().click();
      expect(document.activeElement).toBe(model());
      expect(text()).toContain("Enter a model ID");
      await apply();
      expect(document.activeElement).toBe(model());
    }
    expect(api.testedDecisions).toEqual([]);
    expect(api.saved).toEqual([]);
  });

  it("requires a fresh test after the model changes while the Decisions request is pending", async () => {
    await open("decision");
    select("openai-decisions");
    let resolve!: () => void;
    let calls = 0;
    api.testDecisionKey = () => new Promise<void>((done) => { calls++; resolve = done; });
    testKey().click();
    testKey().click();
    expect(calls).toBe(1);
    expect(testKey().disabled).toBe(true);
    change(model(), "changed-model");
    resolve();
    await flush();
    expect(text()).not.toContain("Decisions API test passed");
    expect(text()).not.toContain("Testing the selected model");
    expect(testKey().disabled).toBe(false);
  });

  it("only checks credentials for Chat Completions and prevents a paid probe under a stale notice", async () => {
    await open("decision");
    select("openai");
    expect(text()).toContain("https://api.openai.com/v1/models");
    expect(text()).toContain("No screenshots or model runs");
    testKey().click();
    await flush();
    expect(text()).toContain("Access to run the selected model is still unverified");
    provider().value = "openai-decisions"; // Programmatic change, without a change event.
    testKey().click();
    await flush();
    expect(text()).toContain("https://api.openai.com/v1/decisions");
    expect(api.testedDecisions).toEqual([["openai", "", false, ""]]);
  });

  it.each([
    ["key_model", "model is unavailable"],
    ["key_response", "expected test answer"],
    ["key_quota", "API quota"],
    ["key_request", "rejected the test request"],
    ["key_timeout", "test timed out"],
  ])("explains %s without saving, retrying or falling back to Luna", async (code, message) => {
    await open("decision");
    select("openai-decisions");
    change(model(), "edited-model");
    const calls: string[] = [];
    api.testDecisionKey = async (_, __, ___, name) => { calls.push(name); throw code; };
    testKey().click();
    await flush();
    expect(text()).toContain(message);
    expect(calls).toEqual(["edited-model"]);
    expect(model().value).toBe("edited-model");
    expect(api.saved).toEqual([]);
  });

  it("only tests displayed HTTPS endpoints and gives a qualified result for custom servers", async () => {
    await open("decision");
    for (const id of ["builtin", "ollama", "lmstudio", "custom"]) {
      select(id);
      expect(testKey().closest("[hidden]")).not.toBeNull();
      testKey().click();
    }
    for (const url of ["http://localhost:8080/v1", "https://user@host.example/v1", "https://host.example/#path"]) {
      change(address(), url);
      testKey().click();
    }
    change(address(), "https://first.example/v1");
    change(key(), crypto.randomUUID());
    address().value = "https://second.example/v1/"; // Autofill without a change event.
    testKey().click();
    expect(api.testedDecisions).toEqual([]);
    expect(key().value).toBe("");
    expect(text()).toContain("https://second.example/v1/models");
    testKey().click();
    await flush();
    expect(text()).toContain("Some servers list models without checking the key");
    select("openrouter");
    expect(text()).toContain("https://openrouter.ai/api/v1/key");
    testKey().click();
    await flush();
    expect(api.testedDecisions).toEqual([["custom", "https://second.example/v1/", false, ""], ["openrouter", "", false, ""]]);
  });

  it.each(["key", "provider", "address"])("drops late test results after a change of %s", async (field) => {
    await open("decision");
    select("custom");
    change(address(), "https://one.example/v1");
    let resolve!: () => void;
    let checks = 0;
    api.testDecisionKey = () => new Promise<void>((done) => { checks++; resolve = done; });
    testKey().click();
    expect(testKey().disabled).toBe(true);
    testKey().click();
    expect(checks).toBe(1);
    if (field === "key") change(key(), crypto.randomUUID());
    if (field === "provider") select("openai");
    if (field === "address") change(address(), "https://two.example/v1");
    resolve();
    await flush();
    expect(text()).not.toContain("Checking key");
    expect(text()).not.toContain("The server accepted");
    expect(testKey().disabled).toBe(false);
  });

  it("shows fixed messages for key errors and never echoes an unexpected provider error", async () => {
    await open("decision");
    select("openai");
    api.testDecisionKey = async () => { throw "key_missing"; };
    testKey().click();
    await flush();
    expect(text()).toContain("Paste an API key");
    const pasted = crypto.randomUUID();
    change(key(), pasted);
    api.testDecisionKey = async () => { throw "key_invalid"; };
    testKey().click();
    await flush();
    expect(text()).toContain("The key was rejected");
    api.testDecisionKey = async (_, __, value) => { throw Error(value); };
    testKey().click();
    await flush();
    expect(text()).toContain("Could not verify this key");
    expect(text().includes(pasted)).toBe(false);
    expect(api.saved).toEqual([]);
  });

  it("saves a separate opt-in for a local vision model and keeps it paused in Private mode", async () => {
    await open("decision");
    select("ollama");
    change(model(), "local-vision");
    expect(vision().checked).toBe(false);
    const disclosure = vision().closest("label")?.textContent;
    expect(disclosure).toContain("http://localhost:11434/v1");
    expect(disclosure).toContain("goal and option descriptions");
    expect(disclosure).toContain("private data");
    expect(disclosure).toContain("approval rules");
    vision().click();
    expect(api.saved).toEqual([]);
    await apply();
    expect(api.settings).toEqual({ ...DEFAULTS, decisionProvider: "ollama", decisionModel: "local-vision", decisionVision: true });
    expect(revoke().hidden).toBe(false);
    expect(enabled().closest("label")?.textContent).toContain("screenshot choices allowed");
    change(enabled(), true);
    await view.show("privacy");
    change(byLabel("Private mode"), true);
    await flush();
    await view.show("decision");
    expect(vision().checked).toBe(true);
    expect(enabled().closest("label")?.textContent).toContain("Paused in Private mode");
    expect(api.settings).toMatchObject({ privateMode: true, decisionVision: true, localDecisionModel: true });
    select("builtin");
    await apply();
    expect(api.settings.decisionVision).toBe(false);
  });

  it("suggests an editable OpenAI vision model only for new choices and waits for consent", async () => {
    await open("decision");
    api.decisionDestinations.push(["openai", ""]);
    select("openai");
    expect(model().value).toBe("gpt-5.4-mini");
    expect(consent().checked).toBe(false);
    expect(vision().checked).toBe(false);
    expect(enabled().checked).toBe(false);
    expect(api.saved).toEqual([]);
    change(model(), "other-vision-model");
    change(consent(), true);
    vision().click();
    await apply();
    expect(api.settings).toEqual({
      ...DEFAULTS, decisionProvider: "openai", decisionModel: "other-vision-model", decisionVision: true,
    });
    select("ollama");
    select("openai");
    expect(model().value).toBe("other-vision-model");
    expect(vision().checked).toBe(false);
  });

  it("never infers permission to share screenshots from permission to send status labels", async () => {
    api.decisionDestinations.push(["openai", ""]);
    await open("decision");
    select("openai");
    change(model(), "example");
    expect(vision().closest("label")?.textContent).toContain("https://api.openai.com/v1");
    expect(vision().closest("label")?.textContent).toContain("API charges may apply");
    change(consent(), true);
    await apply();
    expect(api.settings.decisionVision).toBe(false);
    expect(enabled().closest("label")?.textContent).toContain("Screenshots off");
    vision().click();
    await apply();
    expect(api.settings.decisionVision).toBe(false);
    expect(text()).toContain("Review and allow sharing");
    change(consent(), true);
    await apply();
    expect(api.settings.decisionVision).toBe(true);
    api.decisionKeyStatus = async () => { throw Error("Turning this off must work without the keychain"); };
    revoke().click();
    await flush();
    expect(vision().checked).toBe(false);
    expect(api.settings).toEqual({ ...DEFAULTS, decisionProvider: "openai", decisionModel: "example" });
  });

  it("drops screenshot consent on edits to the provider, model or endpoint", async () => {
    await open("decision");
    select("ollama");
    change(model(), "local");
    change(vision(), true);
    select("custom");
    expect(vision().checked).toBe(false);
    change(address(), "http://localhost:8080/v1");
    change(model(), "model1");
    change(vision(), true);
    change(address(), "http://localhost:8081/v1");
    expect(vision().checked).toBe(false);
    change(vision(), true);
    change(model(), "model2");
    expect(vision().checked).toBe(false);
    change(vision(), true);
    model().value = "model3"; // An autofill can change a value without an input event.
    await apply();
    expect(api.saved).toEqual([]);
    expect(vision().checked).toBe(false);
    expect(text()).toContain("Review screenshot sharing");
  });

  it("does not show a revoked permission as off when the save fails", async () => {
    Object.assign(api.settings, { decisionProvider: "ollama", decisionModel: "local", decisionVision: true });
    await open("decision");
    api.rejectWith = "Could not save";
    revoke().click();
    await flush();
    expect(vision().checked).toBe(true);
    expect(revoke().hidden).toBe(false);
    expect(text()).toContain("Could not save");
  });

  it("keeps screenshot sharing off when a main model save overlaps revocation", async () => {
    Object.assign(api.settings, { decisionProvider: "ollama", decisionModel: "local", decisionVision: true });
    await open("decision");
    const save = api.save.bind(api);
    let release!: () => void;
    const blocked = new Promise<void>((resolve) => { release = resolve; });
    api.save = async (next) => {
      if (next.model.provider === DEFAULTS.model.provider) await blocked;
      await save(next);
    };
    revoke().click();
    await view.show("models");
    button("Use Demo").click();
    await flush();
    release();
    await flush();
    expect(api.saved.map(({ decisionVision }) => decisionVision)).toEqual([false, false]);
    expect(api.settings.model.provider).toBe("demo");
  });

  it.each(["ollama", "lmstudio"])("saves %s separately and keeps the current on/off choice", async (id) => {
    api.decisionKeyStatus = async () => { throw Error("No key needed"); };
    await open("decision");
    select(id);
    expect(key().closest("label")?.hidden).toBe(true);
    expect(text()).toContain("No key required");
    await apply();
    expect(text()).toContain("Enter a model ID");
    expect(document.activeElement).toBe(model());
    model().value = "model:3b";
    expect(api.saved).toEqual([]);
    await apply();
    expect(api.settings).toEqual({ ...DEFAULTS, decisionProvider: id, decisionModel: "model:3b" });
    expect(text()).toContain("Turn on the switch above");
    await view.show("decision");
    expect(provider().value).toBe(id);
    expect(model().value).toBe("model:3b");
    expect(enabled().closest("label")?.textContent).toContain(id === "ollama" ? "Ollama" : "LM Studio");
    change(enabled(), true);
    await flush();
    expect(api.settings).toEqual({ ...DEFAULTS, decisionProvider: id, decisionModel: "model:3b", localDecisionModel: true });
    select("builtin");
    await apply();
    expect(api.settings).toEqual({ ...DEFAULTS, localDecisionModel: true });
  });

  it("requires explicit consent and a separate key, and keeps it out of settings and the main model", async () => {
    api.settings.localDecisionModel = true;
    await open("decision");
    select("openai");
    model().value = "fast-model";
    expect(key().type).toBe("password");
    expect(key().closest("label")?.hidden).toBe(false);
    expect(text()).toContain("https://api.openai.com/v1");
    expect(text()).toContain("API charges may apply");
    await apply();
    expect(text()).toContain("Review and allow sharing");
    change(consent(), true);
    await apply();
    expect(text()).toContain("Paste a decision API key");
    expect(api.saved).toEqual([]);
    key().value = crypto.randomUUID();
    await apply();
    expect(api.decisionDestinations).toEqual([["openai", ""]]);
    expect(api.storedKeys).toEqual([]);
    expect(api.saved).toEqual([{ ...DEFAULTS, localDecisionModel: true, decisionProvider: "openai", decisionModel: "fast-model" }]);
    expect(key().value).toBe("");
    expect(text()).toContain("Key saved for this destination");
    expect(enabled().closest("label")?.textContent).toContain("OpenAI · Chat Completions · fast-model");
    expect(enabled().checked).toBe(true);
    change(consent(), true);
    model().value = "other-model";
    await apply();
    expect(api.settings.decisionModel).toBe("other-model");
    expect(api.decisionDestinations).toHaveLength(1);
    key().value = crypto.randomUUID();
    change(consent(), true);
    await apply();
    expect(api.decisionDestinations).toHaveLength(2);
  });

  it("drops stale key checks, pasted credentials and consent when the destination changes", async () => {
    let answer!: (found: boolean) => void;
    const first = new Promise<boolean>((resolve) => { answer = resolve; });
    api.decisionKeyStatus = async (id) => id === "deepseek" ? first : false;
    await open("decision");
    select("deepseek");
    change(consent(), true);
    key().value = crypto.randomUUID();
    select("custom");
    change(address(), "https://first.example/v1");
    expect(consent().checked).toBe(false);
    expect(key().value).toBe("");
    key().value = crypto.randomUUID();
    change(consent(), true);
    change(address(), "https://second.example/v1");
    answer(true);
    await flush();
    expect(text()).not.toContain("Key saved for this destination");
    expect(key().value).toBe("");
    expect(consent().checked).toBe(false);
    model().value = "fast";
    change(consent(), true);
    key().value = crypto.randomUUID();
    await apply();
    expect(api.decisionDestinations).toEqual([["custom", "https://second.example/v1"]]);
    expect(api.settings.decisionAddress).toBe("https://second.example/v1");
  });

  it("rejects invalid addresses without storing a key or saving the model", async () => {
    await open("decision");
    select("custom");
    model().value = "example";
    for (const url of ["http://host.example", "http://localhost.example", "https://user@host.example", "https://host.example/v1?q=1",
      "https://host.example/#path", "https://host.example/../v1", "https://host.example:0", "https://host.example:"]) {
      change(address(), url);
      await apply();
      expect(text()).toContain("Enter a valid HTTPS base URL");
    }
    expect(api.decisionDestinations).toEqual([]);
    expect(api.saved).toEqual([]);
  });

  it.each(["localhost", "127.0.0.1", "[::1]"])("permits keyless HTTP on %s but requires a key for HTTPS", async (host) => {
    await open("decision");
    select("custom");
    model().value = "example";
    change(address(), `http://${host}:8100/v1`);
    await apply();
    expect(api.settings).toEqual({
      ...DEFAULTS, decisionProvider: "custom", decisionAddress: `http://${host}:8100/v1`, decisionModel: "example",
    });
    change(address(), `https://${host}:8100/v1`);
    change(consent(), true);
    await apply();
    expect(text()).toContain("Paste a decision API key");
    expect(api.saved).toHaveLength(1);
  });

  it("conceals a rejected credential even if the vault includes it in an error", async () => {
    api.storeDecisionKey = async (_, __, pasted) => { throw Error(pasted); };
    await open("decision");
    select("openrouter");
    model().value = "provider/model";
    change(consent(), true);
    const input = crypto.randomUUID();
    key().value = input;
    await apply();
    expect(text()).toContain("Check your system keychain");
    expect(text().includes(input)).toBe(false);
    expect(key().value).toBe("");
    expect(api.saved).toEqual([]);
  });

  it("saves on top of concurrent privacy edits without enabling the model", async () => {
    await open("privacy");
    const save = api.save.bind(api);
    let release!: () => void;
    const held = new Promise<void>((resolve) => { release = resolve; });
    api.save = async (next) => { await held; await save(next); };
    change(byLabel("Ask before every click or keystroke"), true);
    await view.show("mcp");
    change(byLabel("Let other agents use Vayun (MCP)"), true);
    await view.show("decision");
    select("ollama");
    model().value = "small";
    button("Apply model").click();
    release();
    await flush();
    expect(api.settings).toEqual({ ...DEFAULTS, confirmAll: true, mcpEnabled: true, decisionProvider: "ollama", decisionModel: "small" });
  });
});

describe("private mode", () => {
  const shared = () => byLabel<HTMLSelectElement>("Shared app");
  const options = () => [...shared().options].map((option) => option.value);

  it("says what it shares and that it keeps History off", async () => {
    await open("privacy");
    expect(text()).toContain("only the app you pick");
    expect(text()).toContain("Nothing is written to History");
  });

  it("asks for the shared app only while it is on", async () => {
    await open("privacy");
    expect(() => shared()).toThrow();
    change(byLabel("Private mode"), true);
    await flush();
    await flush();
    expect(options()).toEqual(["", "Mail", "Notes"]);
  });

  it("saves the app picked from the running apps", async () => {
    api.settings.privateMode = true;
    await open("privacy");
    const select = shared();
    select.value = "Notes";
    select.dispatchEvent(new Event("change"));
    await flush();
    expect(api.saved.at(-1)).toMatchObject({ privateMode: true, privateApp: "Notes" });
  });

  it("keeps an app picked earlier on the list when it is not running now", async () => {
    api.settings = { ...api.settings, privateMode: true, privateApp: "Numbers" };
    await open("privacy");
    expect(options()).toEqual(["", "Numbers", "Mail", "Notes"]);
    expect(shared().value).toBe("Numbers");
  });

  it("says when the running apps cannot be listed", async () => {
    api.settings.privateMode = true;
    api.appsError = new Error("Couldn't list the running apps.");
    await open("privacy");
    expect(root.querySelector("[role=alert]")?.textContent).toBe("Couldn't list the running apps.");
  });

  it("shows a failure that is only text as it is", async () => {
    api.settings.privateMode = true;
    api.appsError = "The helper is not set up";
    await open("privacy");
    expect(root.querySelector("[role=alert]")?.textContent).toBe("The helper is not set up");
  });

  it("forgets the shared app when the empty choice is picked", async () => {
    api.settings = { ...api.settings, privateMode: true, privateApp: "Mail" };
    await open("privacy");
    const select = shared();
    select.value = "";
    select.dispatchEvent(new Event("change"));
    await flush();
    expect(api.saved.at(-1)).toMatchObject({ privateMode: true, privateApp: null });
  });

  it("stays as it was when turning it on cannot be saved", async () => {
    await open("privacy");
    api.rejectWith = "disk full";
    change(byLabel("Private mode"), true);
    await flush();
    await flush();
    expect(() => shared()).toThrow();
    expect(root.querySelector("[role=alert]")?.textContent).toBe("disk full");
  });
});

describe("history", () => {
  it("says when there is nothing yet", async () => {
    await open("history");
    expect(text()).toContain("No tasks yet");
  });

  it("shows a spoken request as a sentence", async () => {
    api.entries = [{ atMs: 1, request: "GO TO MY CALENDAR", mode: "act", outcome: "done", summary: "Done", steps: 1 }];
    await open("history");
    expect(root.querySelector("[data-part=history] .request")?.textContent).toBe("Go to my calendar");
  });

  it("lists what was asked and how it ended", async () => {
    api.entries = [
      { atMs: 1, request: "Export this report", mode: "act", outcome: "done", summary: "Saved it", steps: 4 },
    ];
    await open("history");
    const row = root.querySelector("[data-part=history] li")?.textContent ?? "";
    expect(row).toContain("Export this report");
    expect(row).toContain("Saved it");
  });

  it("shows the step count and how long each task took, and old entries without a duration still list", async () => {
    api.entries = [
      { atMs: 2, request: "Export this report", mode: "act", outcome: "done", summary: "Saved it", steps: 4, durationMs: 12_000 },
      { atMs: 1, request: "An older task", mode: "act", outcome: "done", summary: "Done", steps: 1 },
    ];
    await open("history");
    const metas = [...root.querySelectorAll("[data-part=history] .meta")].map((node) => node.textContent);
    expect(metas).toEqual(["4 steps · 12s", "1 step"]);
  });

  it("clears the list", async () => {
    api.entries = [{ atMs: 1, request: "x", mode: "act", outcome: "done", summary: "", steps: 0 }];
    await open("history");
    button("Clear history").click();
    await flush();
    expect(text()).toContain("No tasks yet");
  });
});


describe("notes for one app", () => {
  const notesList = () => root.querySelector("[data-part=app-notes]")?.textContent ?? "";
  const addNote = async (app: string, note: string) => {
    change(byLabel("App"), app);
    change(byLabel("Note"), note);
    button("Add note").click();
    await flush();
  };

  it("says when there are no notes yet", async () => {
    await open("notes");
    expect(notesList()).toContain("No notes yet.");
  });

  it("lists each app with its notes", async () => {
    api.notes.apps = [{ app: "Mail", notes: ["Sign emails with 'Best, Sam'"] }];
    await open("notes");
    expect(notesList()).toContain("Mail");
    expect(notesList()).toContain("Sign emails with 'Best, Sam'");
  });

  it("adds a note for an app and clears the note field", async () => {
    await open("notes");
    await addNote("Mail", "Sign emails with 'Best, Sam'");
    expect(api.notes.apps).toEqual([{ app: "Mail", notes: ["Sign emails with 'Best, Sam'"] }]);
    expect(notesList()).toContain("Sign emails with 'Best, Sam'");
    expect(byLabel<HTMLInputElement>("Note").value).toBe("");
  });

  it("shows why a note was refused and keeps what was typed", async () => {
    api.refuseNote = "Mail has 5 notes, the most one app can have. Remove one to add another.";
    await open("notes");
    await addNote("Mail", "One more");
    expect(root.querySelector("[role=alert]")?.textContent).toBe(api.refuseNote);
    expect(byLabel<HTMLInputElement>("Note").value).toBe("One more");
  });

  it("removes a note", async () => {
    api.notes.apps = [{ app: "Mail", notes: ["Be brief", "Sign emails"] }];
    await open("notes");
    root.querySelector<HTMLButtonElement>("[data-part=app-notes] button")?.click();
    await flush();
    expect(api.notes.apps).toEqual([{ app: "Mail", notes: ["Sign emails"] }]);
    expect(notesList()).not.toContain("Be brief");
  });

  it("sends notes unless switched off", async () => {
    await open("notes");
    const never = byLabel<HTMLInputElement>("Never send notes");
    expect(never.checked).toBe(false);
    change(never, true);
    await flush();
    expect(api.notes.neverSend).toBe(true);
  });

  it("shows why the notes cannot be read", async () => {
    api.unreadableNotes = "Your app notes could not be read: expected value at line 1 column 3";
    await open("notes");
    expect(root.querySelector("h1")?.textContent).toBe("Notes for one app");
    expect(root.querySelector("[role=alert]")?.textContent).toBe(api.unreadableNotes);
    expect(byLabel<HTMLInputElement>("Never send notes").disabled).toBe(true);
    expect(button("Add note").disabled).toBe(true);
  });

  it("puts the switch back when turning it on was refused", async () => {
    await open("notes");
    api.refuseNote = "Your app notes could not be saved: disk full";
    const never = byLabel<HTMLInputElement>("Never send notes");
    change(never, true);
    await flush();
    expect(never.checked).toBe(false);
    expect(root.querySelector("[role=alert]")?.textContent).toBe(api.refuseNote);
  });

  it("says notes go to the model provider only with requests for that app", async () => {
    await open("notes");
    expect(text()).toContain("only with a request for that app");
  });
});
