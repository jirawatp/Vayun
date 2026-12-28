import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { defaultBindings } from "../src/core/shortcuts";

const MODEL = { provider: "openrouter", model: "anthropic/claude-haiku-5.5" };

/** The app's commands as the windows call them, on this platform. */
function app(platform: string, asked: string[], answer: (command: string, args: unknown) => unknown = () => undefined): void {
  mockIPC((command, args) => {
    asked.push(command);
    const own = answer(command, args);
    if (own !== undefined) return own;
    switch (command) {
      case "platform": return platform;
      case "get_settings": return { model: MODEL, customAddress: null, voiceSource: "gemini", appearance: "pill", micOn: true };
      case "key_status": return { variable: "OPENROUTER_API_KEY", found: true, addressFound: false };
      case "permission_status": return { accessibility: true, screen: true };
      case "get_bindings": return { toggle: "Alt+Space" };
      case "voice_status": return { available: true, reason: null };
      case "voice_key": return { state: "missing", variables: ["GEMINI_API_KEY"], demo: false };
      case "voice_models": return { missingBytes: 135_013_862, problem: null };
      case "voice_in_use": return "gemini";
      case "voice_on_open": return "gemini";
      default: return null;
    }
  }, { shouldMockEvents: true });
}

async function open(view: string): Promise<void> {
  window.history.replaceState(null, "", `/?view=${view}`);
  document.body.innerHTML = '<div id="root"></div>';
  vi.resetModules();
  await import("../src/main");
}

const button = (name: string): HTMLButtonElement | undefined =>
  [...document.querySelectorAll("button")].find((each) => each.textContent === name || each.getAttribute("aria-label") === name);
const page = (): string => document.body.textContent ?? "";
/** Windows and Linux always show the model page first. */
async function skipModel(): Promise<void> {
  await expect.poll(page).toContain("Choose your model");
  button("Not now")?.click();
}

afterEach(() => {
  vi.unstubAllGlobals();
  clearMocks();
});

it.each(["openai", "qwen"] as const)("sends the previewed %s voice to both speech asset commands without choosing or starting it", async (source) => {
  const requests: [string, unknown][] = [];
  app("windows", [], (command, args) => {
    requests.push([command, args]);
    return undefined;
  });
  const { tauriVoiceSetup } = await import("../src/transport/tauriVoiceSetup");
  await tauriVoiceSetup.models(source);
  await tauriVoiceSetup.download(source);
  expect(requests).toEqual([
    ["voice_models", { source }],
    ["download_voice_models", { source }],
  ]);
});

it("loads settings, platform and shortcuts once before accepting MCP tasks and refreshes bindings on changes", async () => {
  vi.stubGlobal("ResizeObserver", class { observe(): void {} });
  const asked: string[] = [];
  const settings = { model: MODEL, showShortcutHints: false, micOn: false, mode: "dry", defaultView: "pill" };
  app("windows", asked, (command) => {
    if (command === "get_settings") return settings;
    if (command === "get_bindings") return defaultBindings("windows");
    return undefined;
  });
  await open("bar");
  await expect.poll(() => asked).toContain("bar_listening");
  const count = (command: string) => asked.filter((item) => item === command).length;
  expect(count("platform")).toBe(1);
  expect(count("get_bindings")).toBe(1);
  expect(count("get_settings")).toBe(1);
  expect(document.documentElement.dataset["platform"]).toBe("windows");
  await emit("settings-changed", { ...settings, showShortcutHints: true });
  await expect.poll(() => count("get_bindings")).toBe(2);
  expect(count("get_settings")).toBe(1);
});

it("keeps failed IPC details out of the console", async () => {
  vi.stubGlobal("ResizeObserver", class { observe(): void {} });
  const error = vi.spyOn(console, "error").mockImplementation(() => {});
  try {
    app("windows", [], (command) => {
      if (command === "bar_listening") throw new Error("private IPC details");
    });
    await open("bar");
    await expect.poll(() => error.mock.calls.length).toBe(1);
    expect(error.mock.calls.flat().map(String).join(" ")).not.toContain("private IPC details");
  } finally {
    error.mockRestore();
  }
});

describe.each(["windows", "mac"])("on %s", (platform) => {
  let asked: string[];
  beforeEach(() => app(platform, (asked = [])));

  it("offers the voice step in setup, with the missing key and the models", async () => {
    await open("welcome");
    if (platform === "windows") await skipModel();
    await expect.poll(page).toContain("Choose how you talk");
    await expect.poll(page).toContain("Needs your Gemini key");
    expect(page().includes("Streaming (experimental)")).toBe(platform === "windows");
    expect(page()).toContain("Needs local speech models, 135 MB");
    expect(page()).toContain(platform === "mac" ? "DictationYour speech becomes text on this Mac." : "TypingThis computer has no dictation.");
    expect(asked).not.toContain("download_voice_models");
  });

  it("shows the missing key and the models in the bar's Voice list", async () => {
    vi.stubGlobal("ResizeObserver", class { observe(): void {} });
    await open("bar");
    await expect.poll(() => asked).toContain("bar_listening");
    await emit("shortcut", "toggle");
    await expect.poll(() => button("Voice")).toBeDefined();
    button("Voice")?.click();
    await expect.poll(page).toContain("Needs your Gemini key");
    await expect.poll(page).toContain("Needs local speech models, 135 MB");
    expect(button("Download")).toBeDefined();
  });

  it("turns on the voice that starts with the bar when it opens", async () => {
    vi.stubGlobal("ResizeObserver", class { observe(): void {} });
    await open("bar");
    await expect.poll(() => asked).toContain("bar_listening");
    expect(asked).not.toContain("voice_on_open");
    await emit("shortcut", "toggle");
    await expect.poll(page).toContain("Starting cloud voice with Gemini");
  });
});

describe.each([[true, "Talk with a cloud model in the bar."], [false, "Change a task while it runs."]])(
  "on Windows, when the app says that voice only talks: %s", (talks, about) => {
    const key = { state: "missing", variables: ["GEMINI_API_KEY"], demo: false, ...(talks ? { audioOnlyBlocked: false } : {}) };
    let asked: string[];
    let sources: unknown[];
    beforeEach(() => {
      sources = [];
      app("windows", (asked = []), (command, args) => (command === "voice_key" ? (sources.push(args), key) : undefined));
    });

    it("setup promises just that", async () => {
      await open("welcome");
      await skipModel();
      await expect.poll(page).toContain("Needs your Gemini key");
      expect(page()).toContain(`Cloud voice (preview)${about}`);
    });

    it("the bar's Voice list offers the pictures only if a voice can use them", async () => {
      vi.stubGlobal("ResizeObserver", class { observe(): void {} });
      await open("bar");
      await expect.poll(() => asked).toContain("bar_listening");
      await emit("shortcut", "toggle");
      await expect.poll(() => button("Voice")).toBeDefined();
      button("Voice")?.click();
      await expect.poll(page).toContain("Needs your Gemini key");
      expect(document.querySelector("[data-part=cloud-screen-task]")?.closest("label")?.hidden).toBe(talks);
    });

    it("Settings asks the app itself, for the saved voice", async () => {
      const { tauriSettingsApi } = await import("../src/settings/tauriSettingsApi");
      expect(await tauriSettingsApi("windows").voiceReach("qwen")).toEqual({ tasks: !talks, early: false });
      expect([asked, sources]).toEqual([["voice_key"], [{ source: "qwen" }]]);
      expect((await tauriSettingsApi("mac").voiceReach("qwen")).tasks).toBe(true);
      expect(asked).toEqual(["voice_key"]);
    });
  });

describe("on linux, where Cloud voice has no audio device yet", () => {
  let asked: string[];
  beforeEach(() => app("linux", (asked = [])));

  it("leaves the voice step out of setup", async () => {
    await open("welcome");
    await skipModel();
    await expect.poll(page).toContain("How it works");
    expect(page()).not.toContain("Choose how you talk");
    expect(page()).not.toContain("Needs your Gemini key");
    expect(asked).not.toContain("voice_models");
  });

  it("saves no Cloud voice choice, since none starts there", async () => {
    vi.stubGlobal("ResizeObserver", class { observe(): void {} });
    await open("bar");
    await expect.poll(() => asked).toContain("bar_listening");
    await emit("shortcut", "toggle");
    await expect.poll(() => button("Voice")).toBeDefined();
    button("Voice")?.click();
    document.querySelector<HTMLButtonElement>("[data-source=qwen]")?.click();
    document.querySelector<HTMLButtonElement>("[data-part=cloud-switch]")?.click();
    await expect.poll(() => asked).toContain("send_command");
    expect(asked).not.toContain("keep_voice_on");
  });

  it("offers no Cloud voice setup in the bar's Voice list", async () => {
    vi.stubGlobal("ResizeObserver", class { observe(): void {} });
    await open("bar");
    await expect.poll(() => asked).toContain("bar_listening");
    await emit("shortcut", "toggle");
    button("Voice")?.click();
    await new Promise((done) => setTimeout(done, 50));
    expect(page()).not.toContain("Needs your Gemini key");
    expect(page()).not.toContain("Needs local speech models");
    expect(asked).not.toContain("voice_models");
    expect(asked).not.toContain("voice_on_open");
  });
});

it.each([
  ["streaming", "configured", "gemini", "gemini-live"],
  ["dictation", "gemini-live", "dictation", "configured"],
  ["dictation", "qwen-omni", "dictation", "qwen-omni"],
])("keeps %s over %s in one save", async (pick, before, voiceSource, taskModel) => {
  const saves: { voiceSource: string; taskModel: string; keepHistory: boolean }[] = [];
  mockIPC((command, args) => {
    switch (command) {
      case "platform": return "windows";
      case "get_settings": return { model: MODEL, customAddress: null, voiceSource: "gemini", taskModel: before, keepHistory: false };
      case "key_status": return { variable: "OPENROUTER_API_KEY", found: true, source: "keychain", addressFound: false };
      case "get_bindings": return { toggle: "Ctrl+Shift+Space" };
      case "voice_key": return { state: "ready", variables: ["GEMINI_API_KEY"], demo: false };
      case "voice_models": return { missingBytes: 0, problem: null };
      case "voice_in_use": return "gemini";
      case "save_settings": return void saves.push((args as { settings: (typeof saves)[number] }).settings);
      default: return null;
    }
  }, { shouldMockEvents: true });
  await open("welcome");
  await skipModel();
  await expect.poll(page).toContain("Choose how you talk");
  await new Promise((done) => setTimeout(done, 20));
  document.querySelector<HTMLInputElement>(`input[value=${pick}]`)?.click();
  await expect.poll(() => button("Save and continue")?.disabled).toBe(false);
  button("Save and continue")?.click();
  await expect.poll(page).toContain("How it works");
  expect(saves).toHaveLength(1);
  expect(saves[0]).toMatchObject({ voiceSource, taskModel, keepHistory: false });
});

it.each(["windows"])("offers dictation in setup on %s where the web view has speech recognition", async (platform) => {
  app(platform, []);
  vi.stubGlobal("webkitSpeechRecognition", class {});
  await open("welcome");
  await skipModel();
  await expect.poll(page).toContain("DictationThe system's speech recognition may send your audio to its maker.");
  expect(page()).not.toContain("Typing");
});

it.each(["windows", "mac"])("on %s, starts the voice left on with its ticked pictures, and saves the next change", async (platform) => {
  vi.stubGlobal("ResizeObserver", class { observe(): void {} });
  const calls: { command: string; args: unknown }[] = [];
  app(platform, [], (command, args) => {
    calls.push({ command, args });
    switch (command) {
      case "get_settings": return { model: MODEL, micOn: true, defaultView: "pill", privateMode: false, privateApp: null, appearance: "pill",
        voiceSource: "qwen", voiceOn: true, voiceApprovals: true, voicePictures: { qwen: { task: true, idle: true } } };
      case "voice_in_use": case "voice_on_open": return "qwen";
      case "voice_key": return { state: "ready", variables: [], demo: false };
      case "voice_models": return { missingBytes: 0, problem: null };
      default: return undefined;
    }
  });
  const args = (command: string): unknown[] => calls.filter((call) => call.command === command).map((call) => call.args);
  const lines = (): unknown[] => args("send_command").map((sent) => JSON.parse((sent as { line: string }).line));
  await open("bar");
  await expect.poll(() => args("bar_listening").length).toBe(1);
  expect(lines()).toEqual([]);
  await emit("shortcut", "toggle");
  await expect.poll(lines).toEqual([
    { dir: "command", type: "set_live_voice", on: true, voice_provider: "qwen", voice_screen: true, voice_screen_idle: true, voice_answers: true },
  ]);
  button("Cancel")?.click();
  await expect.poll(() => args("keep_voice_on")).toEqual([{ source: null }]);
  button("Voice")?.click();
  (document.querySelector("[data-part=cloud-screen-idle]") as HTMLInputElement).click();
  await expect.poll(() => args("keep_voice_pictures")).toEqual([{ source: "qwen", pictures: { task: true, idle: false } }]);
});

it.each(["windows", "mac"])("on %s, opens in the mode picked before a restart, and saves the next one", async (platform) => {
  vi.stubGlobal("ResizeObserver", class { observe(): void {} });
  const saved: unknown[] = [];
  const asked: string[] = [];
  app(platform, asked, (command, args) => {
    if (command === "keep_mode") saved.push(args);
    return command === "get_settings" ? { model: MODEL, micOn: false, defaultView: "pill", privateMode: false, privateApp: null, mode: "dry" } : undefined;
  });
  await open("bar");
  await expect.poll(() => asked).toContain("bar_listening");
  await emit("shortcut", "toggle");
  await expect.poll(() => button("Dry run")?.getAttribute("aria-pressed")).toBe("true");
  button("Guide")?.click();
  await expect.poll(() => saved).toEqual([{ mode: "guide" }]);
});
