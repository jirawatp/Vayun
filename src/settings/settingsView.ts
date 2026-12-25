import { historyMeta, inSentenceCase } from "../core/format";
import { DEMO_MODEL, formatModelRef, isDemoModel } from "../core/modelRef";
import { ACTIONS, findClashes, isGlobal, keysLabel, keysOf, type Action, type Bindings, type Platform } from "../core/shortcuts";
import { el } from "../ui/dom";
import { wordmark } from "../ui/brand";
import { VOICE_UNAVAILABLE } from "../ui/voice";
import type { View } from "../core/overlayState";
import type { Appearance, HistoryItem, Language, Settings, SettingsApi, UpdateStatus } from "./api";
import { decisionPicker } from "./decisionPicker";
import { createModelPicker, whileLocked } from "./modelPicker";
import { notesPane } from "./notesPane";
import { configuredName, createTaskModes } from "./taskModes";

export interface SettingsView {
  /** Settings another window saved: later changes here are made on top of them. */
  update(next: Settings): void;
  show(pane: string): Promise<void>;
}

const PANES = [
  ["models", "Models"],
  ["appearance", "Appearance"],
  ["shortcuts", "Shortcuts"],
  ["privacy", "Privacy and safety"],
  ["notes", "Notes for one app"],
  ["history", "History"],
  ["updates", "Updates"],
] as const;

type Pane = (typeof PANES)[number][0];

const ACTION_LABELS: Record<Action, string> = {
  toggle: "Open or close",
  pause: "Pause or resume",
  mic: "Microphone",
  modeAct: "Act mode",
  modeDry: "Dry run mode",
  modeGuide: "Guide mode",
  modeBackground: "Background mode",
  allow: "Allow a confirmation",
  skip: "Skip a confirmation",
  rerun: "Run again",
  history: "History",
  settings: "Settings",
};

const VIEWS: [View, string][] = [
  ["pill", "Current step"],
  ["panel", "All steps"],
];

const barPlaces = (platform: Platform): [Appearance, string][] => [
  ["pill", "Top of screen"],
  ["popover", platform === "mac" ? "Under the menu bar icon" : "By the tray icon"],
];

/** Each language by its own name, so a person who reads only that one finds it. */
export const LANGUAGES: [Language, string][] = [
  ["auto", "Automatic"],
  ["en", "English"],
  ["th", "ไทย"],
  ["zh-CN", "中文（简体）"],
  ["ja", "日本語"],
  ["ko", "한국어"],
  ["es", "Español"],
  ["fr", "Français"],
  ["de", "Deutsch"],
];

const isPane = (pane: string): pane is Pane => PANES.some(([id]) => id === pane);

const alert = (message: string): HTMLElement => el("p", { role: "alert", class: "alert" }, [message]);

function field(label: string, control: HTMLElement, hint = ""): HTMLElement {
  const parts: (Node | string)[] = [el("span", { class: "label" }, [label]), control];
  if (hint !== "") parts.push(el("span", { class: "hint" }, [hint]));
  return el("label", { class: "field-row" }, parts);
}

/** One choice out of a few, side by side in one row. */
function segments<T extends string>(name: string, label: string, options: [T, string][], chosen: T, pick: (value: T) => void, hint: string): HTMLElement {
  const buttons = options.map(([value, text]) => {
    const input = el("input", { type: "radio", name, value });
    input.checked = value === chosen;
    input.addEventListener("change", () => input.checked && pick(value));
    return el("label", {}, [input, el("span", {}, [text])]);
  });
  return el("div", { class: "field-row" }, [
    el("span", { class: "label" }, [label]),
    el("div", { class: "segments", role: "radiogroup", "aria-label": label, "aria-describedby": `${name}-hint` }, buttons),
    el("span", { class: "hint", id: `${name}-hint` }, [hint]),
  ]);
}

/** The running version, and the newer release with its Download button when there is one. */
function updateLine(status: UpdateStatus, download: () => Promise<void>): HTMLElement {
  const line = el("div", { "data-part": "update" }, [el("p", {}, [`Vayun ${status.current}`])]);
  if (status.available === null) return line;
  const button = el("button", { type: "button", class: "btn primary" }, ["Download"]);
  button.addEventListener("click", () => {
    line.querySelector("[role=alert]")?.remove();
    download().catch((error: unknown) => line.append(alert(error instanceof Error ? error.message : String(error))));
  });
  line.append(el("p", { class: "ok" }, [`Update available: ${status.available.version}`]), button);
  return line;
}

/** An action whose default keys you gave to another action: it has none until you set some. */
const NOT_SET = "Not set (its key is taken)";

/** Why these keys cannot be bound to the action, or `null` when they can. */
function refusal(action: Action, keys: string, bindings: Bindings, platform: Platform): string | null {
  if (isGlobal(action) && !keys.includes("+")) return `The open shortcut needs Ctrl, ⌥, ⇧ or ⌘ with the key.`;
  const clash = findClashes({ ...bindings, [action]: keys })[0];
  if (clash === undefined) return null;
  return `${keysLabel(clash.keys, platform)} is used by ${clash.actions.map((a) => ACTION_LABELS[a]).join(" and ")}`;
}

/** A button that shows an action's keys; click it, then press new keys. Esc cancels. */
function keyRecorder(action: Action, shown: string, pressed: (keys: string) => void): HTMLButtonElement {
  const button = el("button", { type: "button", class: "btn key-recorder", "data-action": action }, [shown]);
  let recording = false;
  const showKeys = (text: string, listening: boolean): void => {
    recording = listening;
    button.textContent = text;
  };
  button.addEventListener("click", () => showKeys("Press keys…", true));
  button.addEventListener("keydown", (event) => {
    const keys = recording ? keysOf(event) : null;
    if (keys === null) return;
    event.preventDefault();
    showKeys(shown, false);
    if (keys !== "Escape") pressed(keys);
  });
  return button;
}

/** One action's row: its name, its keys to record, Reset when it was changed, and `note` under the keys when given. */
function shortcutRow(
  action: Action,
  shown: string,
  changed: boolean,
  note: string | null,
  record: (action: Action, keys: string) => void,
  reset: (action: Action) => void,
): HTMLElement {
  const parts: HTMLElement[] = [el("span", { class: "label" }, [ACTION_LABELS[action]]), keyRecorder(action, shown, (keys) => record(action, keys))];
  if (changed) {
    const button = el("button", { type: "button", class: "btn link" }, ["Reset"]);
    button.addEventListener("click", () => reset(action));
    parts.push(button);
  }
  if (note !== null) parts.push(el("span", { class: "hint" }, [note]));
  return el("div", { class: "field-row shortcut-row" }, parts);
}

const messageOf = (error: unknown): string => (error instanceof Error ? error.message : String(error));

interface PrivateModeDeps {
  settings: Settings;
  running: () => Promise<string[]>;
  /** Saves these settings on top of the current ones; false when the save failed. */
  change: (patch: Partial<Settings>) => Promise<boolean>;
  reshow: () => void;
  failed: (message: string) => void;
}

/** The Private mode switch and, while it is on, the app it shares. */
function privateModeRows(deps: PrivateModeDeps): HTMLElement[] {
  const input = el("input", { type: "checkbox" });
  input.checked = deps.settings.privateMode;
  input.addEventListener("change", async () => {
    if (await deps.change({ privateMode: input.checked })) deps.reshow();
  });
  const row = field("Private mode", input, "The agent sees and acts in only the app you pick. Nothing is written to History.");
  if (!deps.settings.privateMode) return [row];
  const choose = (app: string | null): void => void deps.change({ privateApp: app });
  return [row, sharedAppField(deps.settings.privateApp, deps.running(), choose, deps.failed)];
}

/** The running apps to share, with the app picked earlier on top when it is not running now. */
function sharedAppField(
  picked: string | null,
  running: Promise<string[]>,
  choose: (app: string | null) => void,
  failed: (message: string) => void,
): HTMLElement {
  const select = el("select");
  const fill = (apps: string[]): void => {
    const names = picked === null || apps.includes(picked) ? apps : [picked, ...apps];
    select.replaceChildren(el("option", { value: "" }, ["Pick an app…"]), ...names.map((name) => el("option", { value: name }, [name])));
    select.value = picked === null ? "" : picked;
  };
  fill([]);
  running.then(fill, (error: unknown) => failed(messageOf(error)));
  select.addEventListener("change", () => choose(select.value === "" ? null : select.value));
  return field("Shared app", select, "Running apps are listed. Steps that reach another app or the whole screen are refused.");
}

/**
 * The Settings window. It reads and writes through the api and holds no rules of its own beyond checking input.
 * `voice` says whether speech recognition exists here; without it the mic switch is greyed out and the mic shortcut says why
 * (`voiceWhy`, when known).
 */
export async function createSettingsView(root: HTMLElement, api: SettingsApi, initial: string, voice: boolean, voiceWhy?: string): Promise<SettingsView> {
  let settings = await api.load();
  let pane: Pane = isPane(initial) ? initial : "models";
  const body = el("section", { class: "pane" });
  const nav = el("nav", { "aria-label": "Settings" });
  root.replaceChildren(el("div", { class: "settings" }, [nav, body]));

  /** Removes the page's own message: the model form keeps its own. */
  const clearAlert = (page: HTMLElement): void => page.querySelector(":scope > [role=alert]")?.remove();

  /** Shows on the open Models page the mode and model in use, and whether Demo is on. */
  let syncModels = (): void => {};
  /** Looks again, on the open Models page, which modes can be picked: a key may have been saved elsewhere. */
  let refreshModes = async (): Promise<void> => {};

  const save = async (next: Settings, where: HTMLElement): Promise<boolean> => {
    clearAlert(where);
    try {
      await api.save(next);
      settings = next;
      return true;
    } catch (error) {
      where.append(alert(messageOf(error)));
      return false;
    }
  };

  type Switch = "showMascot" | "confirmRisky" | "confirmAll" | "pauseOnInput" | "backgroundInput" | "voiceApprovals" | "earlyStart" |
    "keepHistory" | "mcpEnabled" | "mcpApprovals" | "localDecisionModel" | "micOn" | "showShortcutHints" | "checkUpdates";
  // Each save replaces the whole file. Queue switch edits, building the snapshot only when its turn arrives.
  let switchSaves = Promise.resolve();
  const savePrivacy = (patch: Partial<Settings>, where: HTMLElement): Promise<boolean> => {
    const saved = switchSaves.then(() => save({ ...settings, ...patch }, where));
    switchSaves = saved.then(() => {});
    return saved;
  };
  const toggle = (label: string, key: Switch, hint: string, where: HTMLElement) => {
    const input = el("input", { type: "checkbox" });
    input.checked = settings[key];
    let latest = 0;
    input.addEventListener("change", () => {
      const checked = input.checked;
      const edit = ++latest;
      clearAlert(where);
      switchSaves = switchSaves.then(async () => {
        try {
          await api.save({ ...settings, [key]: checked });
          settings = { ...settings, [key]: checked };
        } catch (error) {
          // The file may have been saved even if the running bridge could not receive the new switches.
          settings = await api.load().catch(() => settings);
          if (edit === latest) input.checked = settings[key];
          where.append(alert(messageOf(error)));
        }
      });
    });
    return field(label, input, hint);
  };

  /** A switch shown off and greyed out, which saves nothing. */
  const unavailableToggle = (label: string, why: string) => {
    const input = el("input", { type: "checkbox" });
    input.disabled = true;
    return field(label, input, why);
  };
  const voiceUnavailable = voiceWhy ?? `${VOICE_UNAVAILABLE}.`;

  /** Filled in when the check answers, a few seconds later; the pane is usable meanwhile. */
  const localModelLine = (): HTMLElement => {
    const line = el("div", { "data-part": "local-model" }, [el("p", { class: "hint" }, ["Checking…"])]);
    api.localModelStatus().then(
      (found) => {
        const parts = [el("p", { class: found.status === "ok" ? "ok" : "warn" }, [found.text])];
        if (found.fix !== null) parts.push(el("p", { class: "hint" }, [found.fix]));
        line.replaceChildren(...parts);
      },
      (error: unknown) => line.replaceChildren(el("p", { class: "warn" }, [`Fast local model: not checked (${messageOf(error)})`])),
    );
    return line;
  };

  /** The Start at login switch. The system's login item is its only state, so it asks the system each time it is drawn. */
  const startAtLoginRow = async (where: HTMLElement): Promise<HTMLElement> => {
    const label = "Start at login";
    const row = el("div", { "data-part": "start-at-login" });
    /** Draws what the system says and returns it, or null when the system cannot be read. */
    const fill = async (): Promise<boolean | null> => {
      let on: boolean;
      try {
        on = await api.startAtLogin();
      } catch (error) {
        row.replaceChildren(unavailableToggle(label, `Not available: ${messageOf(error)}`));
        return null;
      }
      const input = el("input", { type: "checkbox" });
      input.checked = on;
      input.addEventListener("change", async () => {
        where.querySelector("[role=alert]")?.remove();
        const asked = input.checked;
        // Locked until fill() draws a fresh switch, so a second change cannot be compared with the first one's answer.
        input.disabled = true;
        try {
          await api.setStartAtLogin(asked);
        } catch (error) {
          where.append(alert(messageOf(error)));
          await fill();
          return;
        }
        // The system can accept a change and keep the item as it was, for example one it cannot remove.
        const now = await fill();
        if (now !== null && now !== asked) {
          where.append(alert(`The system did not change Start at login. It is still ${now ? "on" : "off"}.`));
        }
      });
      row.replaceChildren(field(label, input, "Opens Vayun when you sign in. The microphone stays off and no task starts."));
      return on;
    };
    await fill();
    return row;
  };

  const panes: Record<Pane, (into: HTMLElement) => Promise<void>> = {
    async models(into) {
      const demoOn = el("p", { class: "ok" }, ["Demo is on. Save a model to turn it off."]);
      const demo = el("button", { type: "button", class: "btn" }, ["Use Demo"]);
      const modes = await createTaskModes({
        api,
        settings: () => settings,
        pick: (taskModel) => save({ ...settings, taskModel }, into),
      });
      refreshModes = () => modes.refresh();
      const heading = el("h3");
      syncModels = () => {
        modes.sync();
        heading.textContent = configuredName(settings.model);
        demoOn.hidden = !isDemoModel(settings.model);
        demo.disabled = isDemoModel(settings.model);
      };
      const saved = el("p", { class: "ok", role: "status" });
      const picker = createModelPicker(
        {
          keyStatus: (provider) => api.keyStatus(provider),
          storeKey: async (variable, key) => {
            await api.storeKey(variable, key);
            await modes.refresh();
          },
          saveModel: async (change) => {
            const next = { ...settings, ...change };
            await api.save(next);
            settings = next;
            syncModels();
            clearAlert(into);
          },
        },
        {
          inUse: settings,
          saveLabel: "Save",
          actions: [demo],
          saved: ({ model }) => {
            saved.textContent = `Saved ${formatModelRef(model)}. It applies from the next task.`;
          },
        },
      );
      picker.addEventListener("input", () => (saved.textContent = ""));
      demo.addEventListener("click", async () => {
        if (await whileLocked(demo, () => save({ ...settings, model: DEMO_MODEL }, into))) await show("models");
      });
      syncModels();
      into.append(
        modes.node,
        heading,
        demoOn,
        picker,
        saved,
        el("p", { class: "hint" }, [
          "Demo plays a scripted task so you can see Vayun work with no key. No model runs, nothing is sent over the network, and nothing is clicked or typed.",
        ]),
      );
      into.append(el("h3", {}, ["Fast local model"]), localModelLine());
    },
    async appearance(into) {
      into.append(
        toggle("Show mascot", "showMascot", "The mascot shows how the task is going. Click it to open the bar, drag it anywhere, or right-click it to hide it until the next start. Turn this off and on to bring it back sooner.", into),
        segments("appearance", "Bar position", barPlaces(api.platform()), settings.appearance,
          (appearance) => void save({ ...settings, appearance }, into), api.platform() === "linux" ? "On Linux the bar opens at the top of the screen either way." : "Where the bar opens."),
        segments("defaultView", "While a task runs", VIEWS, settings.defaultView,
          (defaultView) => void save({ ...settings, defaultView }, into),
          "Applies to the next task you send. The open shortcut switches a running task to all steps."),
      );
      const micLabel = "Microphone on when the bar opens";
      into.append(voice ? toggle(micLabel, "micOn", "You can always type instead.", into) : unavailableToggle(micLabel, voiceUnavailable));
      into.append(await startAtLoginRow(into));
      const language = el("select", { name: "language" });
      language.replaceChildren(...LANGUAGES.map(([value, label]) => el("option", { value }, [label])));
      language.value = settings.language ?? "auto";
      language.addEventListener("change", async () => {
        if (!(await save({ ...settings, language: language.value as Language }, into))) language.value = settings.language ?? "auto";
      });
      into.append(
        el("h3", {}, ["Language"]),
        field(
          "My language",
          language,
          "The language you speak and type in. Speech recognition listens for it, and the agent writes its steps and answers in it. " +
            "Automatic guesses from what you say and type. Cloud voice takes a change the next time you turn it on.",
        ),
      );
    },
    async shortcuts(into) {
      const bindings = (await api.bindings()) as Bindings;
      const platform = api.platform();
      const store = async (shortcuts: Record<string, string>): Promise<void> => {
        if (await save({ ...settings, shortcuts }, into)) await show("shortcuts");
      };
      const record = (action: Action, pressed: string): void => {
        into.querySelector("[role=alert]")?.remove();
        const refused = refusal(action, pressed, bindings, platform);
        if (refused !== null) return void into.append(alert(refused));
        void store({ ...settings.shortcuts, [action]: pressed });
      };
      const reset = (action: Action): void => {
        const { [action]: _dropped, ...rest } = settings.shortcuts;
        void store(rest);
      };
      const row = (action: Action): HTMLElement =>
        shortcutRow(
          action,
          bindings[action] === "" ? NOT_SET : keysLabel(bindings[action], platform),
          action in settings.shortcuts,
          action === "mic" && !voice ? voiceUnavailable : null,
          record,
          reset,
        );
      into.append(
        el("h3", {}, ["Anywhere"]),
        ...ACTIONS.filter(isGlobal).map(row),
        el("p", { class: "hint" }, ["Stop: Esc Esc (press Esc twice within a second) while a task runs. This one is fixed."]),
        el("h3", {}, ["In the panel"]),
        ...ACTIONS.filter((action) => !isGlobal(action)).map(row),
        el("p", { class: "hint" }, ["These work while the panel is open and has the keyboard. Click a shortcut, then press the new keys."]),
        toggle("Show shortcuts on buttons", "showShortcutHints", "Each button in the overlay shows its key.", into),
      );
    },
    async privacy(into) {
      into.append(el("p", { class: "hint" }, [
        "Changes to confirmation and pause settings apply to the current task. An open question still needs your answer. A paused task waits for Resume.",
      ]));
      into.append(
        toggle(
          "Ask before sending, deleting or paying",
          "confirmRisky",
          "The agent asks before steps that look like these. This is best effort: it goes by how the agent names each step.",
          into,
        ),
        toggle("Ask before every click or keystroke", "confirmAll", "The sure way: the agent asks before each step that changes anything.", into),
        toggle(
          "Pause when I use the mouse or keyboard",
          "pauseOnInput",
          "Act mode only: if you touch the mouse or keyboard just before the agent clicks or types, it pauses. Resume carries on. " +
            "In Background mode they pause it only during a step that takes over the mouse and keyboard.",
          into,
        ),
        toggle(
          "Approve confirmations by voice",
          "voiceApprovals",
          "With cloud voice on, say “yes” or “确认” to approve a step, or “no” or “不要” to decline. “Okay” and “好的” leave the question open. " +
            "Voice can mishear you and cannot identify speakers. Turn off to answer only by clicking. Applies the next time you turn cloud voice on.",
          into,
        ),
        toggle(
          "Start while I am still speaking (experimental)",
          "earlyStart",
          "With cloud voice on, a task starts on your first words, before you finish the sentence. It can type or click on half-heard words, " +
            "such as part of a name. Your model provider then gets your words as you say them, also words meant for somebody else. " +
            "Applies from the next task. If cloud voice was on, turn it on again in the panel, or open the bar again.",
          into,
        ),
      );
      if (api.platform() === "windows") {
        into.append(
          toggle(
            "Send input directly to controls (Windows)",
            "backgroundInput",
            "Click and type in supported windows without using global input. Apps may still come forward. Your pause setting above still applies in Act mode.",
            into,
          ),
        );
      }
      into.append(
        ...privateModeRows({
          settings,
          running: () => api.runningApps(),
          change: (patch) => savePrivacy(patch, into),
          reshow: () => void show("privacy"),
          failed: (message) => into.append(alert(message)),
        }),
        toggle("Keep history", "keepHistory", "What you asked and how it ended. No screenshots.", into),
        toggle("Let other agents use Vayun (MCP)", "mcpEnabled", "Lets tools like Codex start tasks here.", into),
        toggle(
          "Ask in my MCP client first",
          "mcpApprovals",
          "Let a client such as Codex ask you and relay your answer. Use only with clients you trust to ask you first. " +
            "Vayun asks here if forms are unavailable, a picture needs review or Private mode is on. Turn off to always answer in Vayun.",
          into,
        ),
        decisionPicker({
          api,
          settings: () => settings,
          toggle: (label, hint) => toggle(label, "localDecisionModel", hint, into),
          apply: (patch) => savePrivacy(patch, into),
        }),
      );
    },
    notes: (into) => notesPane(into, api),
    async history(into) {
      const list = el("ul", { "data-part": "history", class: "history" });
      const fill = (entries: HistoryItem[]) => {
        if (entries.length === 0) return list.replaceChildren(el("li", { class: "empty" }, ["No tasks yet."]));
        list.replaceChildren(
          ...entries.map((entry) =>
            el("li", { "data-outcome": entry.outcome }, [
              el("span", { class: "request" }, [inSentenceCase(entry.request)]),
              el("span", { class: "summary" }, [entry.summary || entry.outcome]),
              el("span", { class: "meta" }, [historyMeta(entry.steps, entry.durationMs)]),
              el("span", { class: "when" }, [new Date(entry.atMs).toLocaleString()]),
            ]),
          ),
        );
      };
      const clear = el("button", { type: "button", class: "btn" }, ["Clear history"]);
      clear.addEventListener("click", async () => {
        await api.clearHistory();
        fill([]);
      });
      fill(await api.history());
      into.append(list, clear);
    },
    async updates(into) {
      into.append(
        updateLine(await api.updateStatus(), () => api.openUpdate()),
        toggle("Check for updates", "checkUpdates", "Asks GitHub once a day for the latest release. It never installs anything.", into),
      );
    },
  };

  const brand = wordmark();

  const render = async (): Promise<void> => {
    nav.replaceChildren(
      brand,
      ...PANES.map(([id, label]) => {
        const item = el("button", { type: "button", class: "nav-item" }, [label]);
        if (id === pane) item.setAttribute("aria-current", "page");
        item.addEventListener("click", () => void show(id));
        return item;
      }),
    );
    const label = PANES.find(([id]) => id === pane)?.[1] ?? "";
    const content = el("div", { class: "pane-body" });
    await panes[pane](content);
    body.replaceChildren(el("h1", {}, [label]), content);
  };

  const show = async (next: string): Promise<void> => {
    pane = isPane(next) ? next : "models";
    await render();
  };

  await render();
  const update = (next: Settings): void => {
    settings = next;
    syncModels();
    if (pane === "models") void refreshModes();
  };

  return { show, update };
}
