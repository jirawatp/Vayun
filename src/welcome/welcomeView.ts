// The first-run window: one page per missing permission, one for the model and its key, then how to start.
// Start with the Demo instructions before checking any permissions or keys. Windows and Linux also offer a model list.
// Pages that are already done are left out, and a permission page moves on by itself once
// the permission is turned on in System Settings.
import { DEMO_MODEL, isDemoModel } from "../core/modelRef";
import { keysLabel, type Platform } from "../core/shortcuts";
import { createModelPicker, isReady, whileLocked, type ModelChoice, type ModelPickerApi } from "../settings/modelPicker";
import { el, setShown, setText } from "../ui/dom";
import { wordmark } from "../ui/brand";
import { ProviderList } from "./providerList";
import { CLOUD_SOURCES, VoiceChecklist, type CloudSource, type VoiceSetupApi, type VoiceSource } from "../ui/voiceChecklist";
import { askReach, FULL_REACH, TALK_ONLY, type VoiceReach } from "../ui/voiceReach";

export interface Permissions {
  accessibility: boolean;
  screen: boolean;
}

/** Streaming: Gemini Live does the tasks. Only Windows offers it here, where the voice has a session of its own. */
export interface StreamingApi {
  chosen(): Promise<boolean>;
  /** Keeps the voice, and whether Streaming does the tasks, in one save. */
  choose(source: VoiceSource, on: boolean): Promise<void>;
}

/** Everything the welcome window needs from the core. */
export interface WelcomeApi extends ModelPickerApi {
  platform(): Platform;
  /** Rejects with a message a person can read when the agent is not set up. */
  permissions(): Promise<Permissions>;
  /** Opens System Settings at the first missing permission, with the helper's guide beside it. */
  openGuide(): Promise<void>;
  /** Forgets what macOS granted the helper for this permission, so it can be turned on again. */
  resetPermission(permission: PermissionStep): Promise<void>;
  /** The model in use now, and the Custom provider's address. */
  choice(): Promise<ModelChoice>;
  /** The keys that open the bar, such as "Alt+Space". */
  openShortcut(): Promise<string>;
  /** Sets cloud voice up, or null where it does not run. */
  voice: VoiceSetupApi | null;
  /** Offers Streaming on the voice page, or null where setup leaves it to Settings. */
  streaming: StreamingApi | null;
  /** Looks again for keys in the person's environment variables. */
  recheckKeys(): Promise<void>;
  /** Whether speech can be typed for the person without cloud voice. */
  dictation: boolean;
  close(): void;
}

export interface Timer {
  every(ms: number, fn: () => void): () => void;
  after(ms: number, fn: () => void): void;
}

export const browserTimer: Timer = {
  every: (ms, fn) => {
    const id = setInterval(fn, ms);
    return () => clearInterval(id);
  },
  after: (ms, fn) => void setTimeout(fn, ms),
};

/** How often a permission page asks whether the permission was turned on. */
export const POLL_MS = 1000;
/** How long "Done" shows before the next page. */
export const ADVANCE_MS = 600;
/** How long a permission page waits before it offers to reset a switch that is on but grants nothing. */
export const STALE_MS = 15000;
/** The helper that System Settings lists, since it is what sees and clicks. */
const HELPER = "Jiuwen CUA";

export type PermissionStep = "accessibility" | "screen";
type Step = PermissionStep | "model" | "voice" | "ready";

const PERMISSION_PAGES: Record<PermissionStep, { title: string; body: string; name: string }> = {
  accessibility: {
    title: "Let Vayun use your apps",
    body: `Accessibility lets the agent click and type for you. In the list that opens, turn on ${HELPER}: it is the helper Vayun works through.`,
    name: "Accessibility",
  },
  screen: {
    title: "Let Vayun see your screen",
    body: `Screen Recording lets the agent see what it is doing. Turn on ${HELPER} in the list, as before.`,
    name: "Screen Recording",
  },
};

export async function createWelcomeView(root: HTMLElement, api: WelcomeApi, timer: Timer = browserTimer): Promise<void> {
  const platform = api.platform();
  const mac = platform === "mac";
  let choice = await api.choice();
  let modelReady = isDemoModel(choice.model) || isReady(choice, await api.keyStatus(choice.model.provider));
  let granted: Permissions;
  try {
    // Demo needs neither permission, so it is not blocked when the helper is not set up.
    granted =
      mac && !isDemoModel(choice.model) ? await api.permissions() : { accessibility: true, screen: true };
  } catch (error) {
    root.replaceChildren(
      el("main", { class: "welcome" }, [
        wordmark(),
        el("h1", {}, ["Finish setting up"]),
        el("p", {}, [error instanceof Error ? error.message : String(error)]),
        actions(button("Close", "primary", () => api.close())),
      ]),
    );
    return;
  }
  const shortcut = keysLabel(await api.openShortcut(), platform);

  const steps: Step[] = !mac
    ? ["model", ...voiceStep(api), "ready"]
    : isDemoModel(choice.model)
      ? ["ready"]
      : [
          ...(granted.accessibility ? [] : ["accessibility" as const]),
          ...(granted.screen ? [] : ["screen" as const]),
          ...(modelReady ? [] : ["model" as const]),
          ...voiceStep(api),
          "ready",
        ];
  let index = isDemoModel(choice.model) ? steps.length - 1 : 0;
  let stopPolling: () => void = () => {};

  const go = (by: 1 | -1): void => {
    stopPolling();
    stopPolling = () => {};
    index = Math.max(0, Math.min(index + by, steps.length - 1));
    // Demo has no cloud voice.
    if (steps[index] === "voice" && isDemoModel(choice.model)) index += by;
    render();
  };
  const next = (): void => go(1);
  const back = (): HTMLElement[] => (mac || index === 0 ? [] : [button("Back", "", () => go(-1))]);

  function progress(): HTMLElement {
    if (isDemoModel(choice.model) && steps[index] === "ready") return el("div", { class: "progress" }, ["Demo"]);
    return el("div", { class: "progress", "aria-label": `Step ${index + 1} of ${steps.length}` }, [
      el("span", { class: "dots" }, steps.map((_, i) => el("span", { class: i === index ? "dot on" : i < index ? "dot past" : "dot" }))),
      `Step ${index + 1} of ${steps.length}`,
    ]);
  }

  function permissionPage(step: PermissionStep): HTMLElement[] {
    const page = PERMISSION_PAGES[step];
    const status = el("p", { class: "status", role: "status" }, [el("span", { class: "spinner" }), `Waiting for ${page.name}…`]);
    stopPolling = timer.every(POLL_MS, () => {
      void api
        .permissions()
        .then((now) => {
          granted = now;
          if (!now[step] || steps[index] !== step) return;
          stopPolling();
          status.replaceChildren(el("span", { class: "ok" }, ["✓ Done"]));
          timer.after(ADVANCE_MS, () => {
            if (steps[index] === step) next();
          });
        })
        .catch(() => {});
    });
    const stale = el("div", { class: "stale" });
    // Once the page has moved on, `stale` is no longer on screen, so filling it shows nothing.
    timer.after(STALE_MS, () => stale.replaceChildren(...staleOffer(api, step, granted[step])));
    return [
      el("h1", {}, [page.title]),
      el("p", {}, [page.body]),
      actions(
        button("Open System Settings", "primary", () => void api.openGuide()),
        button("Not now", "", next),
      ),
      status,
      el("p", { class: "hint" }, ["Not in the list? Drag the app tile from the guide into it."]),
      stale,
    ];
  }

  function modelPage(): HTMLElement[] {
    const error = el("p", { class: "alert", role: "alert" });
    const chosen = (saved: ModelChoice): void => {
      choice = saved;
      modelReady = true;
      next();
    };
    const demo = button("Use Demo", "", () => void chooseDemo());
    async function chooseDemo(): Promise<void> {
      error.textContent = "";
      try {
        await whileLocked(demo, () => api.saveModel({ model: DEMO_MODEL }));
        chosen({ ...choice, model: DEMO_MODEL });
      } catch (failure) {
        error.textContent = failure instanceof Error ? failure.message : String(failure);
      }
    }
    const later = "You can change the model later in Settings → Models.";
    const list = mac ? {} : { chooser: new ProviderList(api) };
    const skip = button("Not now", "", () => void skipped());
    async function skipped(): Promise<void> {
      // The key may have been found by Check again.
      if (!mac && !isDemoModel(choice.model)) {
        modelReady = await api.keyStatus(choice.model.provider).then((status) => isReady(choice, status), () => modelReady);
      }
      next();
    }
    return [
      el("h1", {}, ["Choose your model"]),
      el("p", {}, [mac ? `Use a cloud provider or a model on this computer. ${later}` : `Vayun looked for keys in your environment variables and the system keychain. ${later}`]),
      createModelPicker(api, { inUse: choice, saveLabel: "Save and continue", actions: [demo, skip], saved: chosen, ...list }),
      error,
      el("p", { class: "hint" }, [
        "No key? Demo plays a scripted task. No model runs, nothing is sent over the network, and nothing is clicked or typed.",
      ]),
    ];
  }

  function readyPage(): HTMLElement[] {
    const howDemo = el("p", {}, [
      "Demo is on. The mic starts off. No model runs, and the scripted task sends nothing over the network. It never clicks or types in your apps.",
    ]);
    const tryDemo = el("p", {}, [
      "Press ",
      el("kbd", {}, [shortcut]),
      ", then type anything to play the demo. Press ",
      el("kbd", {}, ["Esc"]),
      " twice to stop. To use a local or cloud model, go to Settings → Models.",
    ]);
    if (isDemoModel(choice.model)) {
      const choose = mac ? [] : [button("Choose a model", "", () => go(-1))];
      return [el("h1", {}, ["You're set"]), howDemo, tryDemo, actions(button("Start", "primary", () => api.close()), ...choose)];
    }
    const missing = [
      ...(granted.accessibility ? [] : ["Accessibility"]),
      ...(granted.screen ? [] : ["Screen Recording"]),
      ...(modelReady ? [] : ["a model"]),
    ];
    if (!mac) return howItWorks(api, shortcut, missing, [button("Start", "primary", () => api.close()), ...back()]);
    const how = el("p", {}, [`Press `, el("kbd", {}, [shortcut]), `, then type what to do. Press Esc twice to stop it.`]);
    if (missing.length === 0) {
      return [el("h1", {}, ["You're set"]), how, actions(button("Start", "primary", () => api.close()))];
    }
    return [
      el("h1", {}, ["Almost set"]),
      el("p", {}, [`The agent can't act until it has ${missing.join(" and ")}. Open this window again from the menu bar: Permissions and key…`]),
      how,
      actions(button("Start", "primary", () => api.close())),
    ];
  }

  const pages: Record<Step, () => HTMLElement[]> = {
    accessibility: () => permissionPage("accessibility"),
    screen: () => permissionPage("screen"),
    model: modelPage,
    voice: () => voicePage(api.voice as VoiceSetupApi, api.streaming, withoutCloud(api), next, back()),
    ready: readyPage,
  };

  function render(): void {
    const step = steps[index] ?? "ready";
    const header = el("header", {}, [wordmark(), progress()]);
    root.replaceChildren(el("main", { class: "welcome" }, [header, ...pages[step]()]));
    root.querySelector<HTMLElement>("select")?.focus();
  }

  render();
}

/** The last page on Windows and Linux: how to start, pause and stop the agent, and when it asks. */
function howItWorks(api: WelcomeApi, shortcut: string, missing: string[], buttons: HTMLElement[]): HTMLElement[] {
  const voice = api.voice === null
    ? "Cloud voice and Streaming are not available on Linux yet."
    : "Cloud voice stays off until you turn it on under Voice.";
  const lines: (string | HTMLElement)[][] = [
    ["Press ", el("kbd", {}, [shortcut]), `, then type what to do.`],
    ["It sees your screen and uses your mouse and keyboard. Use them yourself, and it pauses."],
    ["Press ", el("kbd", {}, ["Esc"]), " twice to stop it."],
    ["By default, it asks before each step that clicks or types. Check the target and content before allowing it."],
    [voice],
    ["To change a key, open Setup and keys… from the tray icon."],
  ];
  const gap = `The agent can't act until it has ${missing.join(" and ")}. Go back, or open this window again from the tray icon: Setup and keys…`;
  return [
    el("h1", {}, [missing.length === 0 ? "How it works" : "Almost set"]),
    ...(missing.length === 0 ? [] : [el("p", {}, [gap])]),
    el("ul", { class: "how" }, lines.map((line) => el("li", {}, line))),
    actions(...buttons),
  ];
}

const voiceStep = (api: WelcomeApi): Step[] => (api.voice === null ? [] : ["voice"]);

const VOICES: CloudSource[] = [CLOUD_SOURCES.gemini, CLOUD_SOURCES.openai, CLOUD_SOURCES.openrouter, CLOUD_SOURCES.qwen];

function voiceOption(value: string, title: string, about: string): { box: HTMLInputElement; node: HTMLElement } {
  const box = el("input", { type: "radio", name: "voice", value });
  return { box, node: el("label", { class: "voice-option" }, [box, el("strong", {}, [title]), el("span", { class: "hint" }, [about])]) };
}

/** The choice that keeps cloud voice off: its name, and what happens to what the person says. */
function withoutCloud(api: WelcomeApi): [title: string, about: string] {
  if (!api.dictation) return ["Typing", "This computer has no dictation. Free."];
  const where = api.platform() === "mac" ? "Your speech becomes text on this Mac." : "The system's speech recognition may send your audio to its maker.";
  return ["Dictation", `${where} Free.`];
}

/** What cloud voice is for, as far as the app has said what it can do. */
const cloudAbout = ({ tasks }: VoiceReach): string =>
  `${tasks ? "Change a task while it runs." : "Talk with a cloud model in the bar."} The provider bills you.`;

const speechGoes = ({ maker }: CloudSource): string => `When you turn it on, your speech goes to ${maker}.`;

/** How the person talks. Picking cloud voice keeps the choice and turns no microphone on here. */
function voicePage(
  api: VoiceSetupApi,
  streaming: StreamingApi | null,
  free: [title: string, about: string],
  next: () => void,
  back: HTMLElement[],
): HTMLElement[] {
  const dictation = voiceOption("dictation", ...free);
  const cloud = voiceOption("cloud", "Cloud voice (preview)", cloudAbout(api.windows ? TALK_ONLY : FULL_REACH));
  if (api.windows) void askReach(api, null).then((reach) => setText(cloud.node.querySelector(".hint") as HTMLElement, cloudAbout(reach)));
  const stream = voiceOption("streaming", "Streaming (experimental)", "Gemini Live does your tasks. It may get steps wrong. Voice and tasks have a session each.");
  const list = el("select", { "aria-label": "Voice provider" }, VOICES.map(({ id, label }) => el("option", { value: id }, [label])));
  const goes = el("p", { class: "hint" });
  const error = el("p", { class: "alert", role: "alert" });
  const save = button("Save and continue", "primary", () => void keep());
  const checklist = new VoiceChecklist(api, () => void (save.disabled = checklist.ready !== true), () => {});
  const details = el("div", { class: "voice-details" }, [list, goes, checklist.node]);
  const picked = (): CloudSource =>
    stream.box.checked ? CLOUD_SOURCES.gemini : (VOICES.find(({ id }) => id === list.value) as CloudSource);
  function draw(): void {
    const online = cloud.box.checked || stream.box.checked;
    setShown(details, online);
    setShown(list, cloud.box.checked);
    setText(goes, stream.box.checked
      ? "For typed tasks too, Google gets your request, window text and screenshots. It gets your speech when you turn on cloud voice."
      : speechGoes(picked()));
    checklist.show(online ? picked() : null);
  }
  async function keep(): Promise<void> {
    save.disabled = true;
    error.textContent = "";
    try {
      const source = dictation.box.checked ? "dictation" : (picked().id as VoiceSource);
      await (streaming === null ? api.choose(source) : streaming.choose(source, stream.box.checked));
      next();
    } catch (failure) {
      save.disabled = false;
      error.textContent = failure instanceof Error ? failure.message : String(failure);
    }
  }
  let touched = false;
  for (const node of [dictation.box, cloud.box, stream.box, list]) {
    node.addEventListener("change", () => {
      touched = true;
      draw();
    });
  }
  dictation.box.checked = true;
  draw();
  void Promise.all([api.chosen(), streaming === null ? false : streaming.chosen()]).then(([kept, on]) => {
    if (touched || (kept === "dictation" && !on)) return;
    (on ? stream : cloud).box.checked = true;
    if (kept !== "dictation") list.value = kept;
    draw();
  }, () => {}); // Unread, the page starts on dictation, where the person can pick.
  return [
    el("h1", {}, ["Choose how you talk"]),
    el("p", {}, [streaming === null
      ? "You can change this later under Voice in the bar."
      : "Change it later under Voice in the bar, or Streaming in Settings → Models."]),
    dictation.node, cloud.node, ...(streaming === null ? [] : [stream.node]), details, error,
    actions(save, button("Not now", "", next), ...back),
  ];
}

/** What a permission page shows when its switch may be on for another build of the helper. */
function staleOffer(api: WelcomeApi, step: PermissionStep, arrived: boolean): HTMLElement[] {
  if (arrived) return [];
  const note = el("p", { class: "hint" }, [
    `Already on? That switch may belong to another copy of ${HELPER}. Reset it, then turn it on again.`,
  ]);
  const error = el("p", { class: "alert", role: "alert" });
  const reset = button("Reset and ask again", "", () => void run());
  async function run(): Promise<void> {
    reset.disabled = true;
    error.textContent = "";
    try {
      await api.resetPermission(step);
      note.textContent = `Reset. Drag ${HELPER} from the guide into the list, then turn it on.`;
      await api.openGuide();
    } catch (failure) {
      error.textContent = failure instanceof Error ? failure.message : String(failure);
    }
    reset.disabled = false;
  }
  return [note, actions(reset), error];
}

function button(label: string, kind: string, onClick: () => void): HTMLButtonElement {
  const node = el("button", { type: "button", class: kind ? `btn ${kind}` : "btn" }, [label]);
  node.addEventListener("click", onClick);
  return node;
}

function actions(...buttons: HTMLElement[]): HTMLElement {
  return el("div", { class: "actions" }, buttons);
}
