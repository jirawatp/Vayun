// How tasks run: the configured model decides each step, or a realtime model does.
import { isDemoModel, type ModelRef } from "../core/modelRef";
import { PROVIDER_LIST, type ProviderInfo } from "../core/providers";
import type { Platform } from "../core/shortcuts";
import { el, setShown, setText } from "../ui/dom";
import { CLOUD_SOURCES } from "../ui/voiceChecklist";
import type { BrainId, BrainStatus, Settings, SettingsApi, TaskModel } from "./api";

export interface TaskModesDeps {
  api: Pick<SettingsApi, "brainStatus" | "storeKey" | "platform">;
  settings: () => Settings;
  /** Saves the pick, and says why when it could not; false then. */
  pick: (taskModel: TaskModel) => Promise<boolean>;
}

export interface TaskModes {
  node: HTMLElement;
  /** Shows the settings as they are now. */
  sync(): void;
  /** Looks again which realtime models have their key, and shows it. */
  refresh(): Promise<void>;
}

const GOOGLE = PROVIDER_LIST.find(({ id }) => id === "google") as ProviderInfo;
const GEMINI_KEY = GOOGLE.keyVariable as string;
type Brains = Record<BrainId, BrainStatus>;
const NOT_CHECKED: BrainStatus = { available: false, missing: [], capUsd: 0 };

/** "Cloud model", or "Your model" where it may run on this computer. */
export function configuredName({ provider }: ModelRef): string {
  const address = PROVIDER_LIST.find(({ id }) => id === provider)?.address;
  return address === null || address?.startsWith("http://localhost") ? "Your model" : "Cloud model";
}

const effective = (settings: Settings): TaskModel => (settings.privateMode ? "configured" : settings.taskModel);

const spend = ({ capUsd }: BrainStatus): string => `Actions stop at $${capUsd.toFixed(2)} until the agent restarts.`;

function brainHint(id: BrainId, status: BrainStatus, settings: Settings, platform: Platform): string {
  if (id === "gemini-live" && platform === "linux") return "Not available on Linux yet.";
  if (settings.privateMode) {
    const back = settings.taskModel === id ? " It comes back when you turn Private mode off." : "";
    return `Off in Private mode: your model below runs every task.${back}`;
  }
  if (id === "qwen-omni") {
    if (status.missing.length > 0) return `Needs ${status.missing.join(", ")} set in your shell.`;
    return `Alibaba Cloud Model Studio gets your request, window text and screenshots of the apps it works in. Billed to your DashScope key. ${spend(status)}`;
  }
  const what = "One Gemini Live session hears you and acts. Faster, but it may get steps wrong.";
  if (status.missing.length > 0) return `${what} Needs a Gemini API key. Get one at ${GOOGLE.keyPage}.`;
  return `${what} Google gets your request, window text and screenshots. Billed to your Gemini key. ${spend(status)}`;
}

/** Whether to ask for the Gemini key: it is missing, and Streaming could be picked with it. */
const asksForKey = ({ missing }: BrainStatus, settings: Settings, platform: Platform): boolean =>
  platform !== "linux" && !settings.privateMode && missing.length > 0;

/** What the person has to know beside the pick: that Demo ignores it, or how to talk to Streaming. */
function noteFor(settings: Settings): string {
  if (isDemoModel(settings.model)) return "Demo is on, so a scripted task plays in any mode.";
  if (effective(settings) !== "gemini-live") return "";
  switch (settings.voiceSource) {
    case null:
    case "gemini":
    case "dictation":
      return "Typed tasks work now. To talk to it, open Voice in the panel and turn on Gemini.";
    default:
      return `Your voice goes to ${CLOUD_SOURCES[settings.voiceSource].maker} and your tasks to Google. To use one session for both, pick Gemini under Voice in the panel.`;
  }
}

interface Row {
  value: TaskModel;
  node: HTMLElement;
  input: HTMLInputElement;
  name: HTMLElement;
  hint: HTMLElement;
}

function modeRow(value: TaskModel, label: string, extras: HTMLElement[]): Row {
  const hintId = `task-model-${value}-hint`;
  const input = el("input", { type: "radio", name: "taskModel", value, "aria-describedby": hintId });
  const name = el("span", { class: "mode-name" }, [label]);
  const hint = el("span", { class: "hint", id: hintId });
  const node = el("div", { class: "mode-row", "data-part": `task-model-${value}` }, [el("label", {}, [input, name]), hint, ...extras]);
  return { value, node, input, name, hint };
}

/** The Gemini key, asked for where it is missing: the model form below would also change the configured model. */
function geminiKeyField(store: (key: string) => Promise<void>): HTMLElement {
  const key = el("input", { type: "password", spellcheck: "false", autocomplete: "off", placeholder: "Paste your Gemini key", "aria-label": "Gemini API key" });
  const button = el("button", { type: "submit", class: "btn" }, ["Save key"]);
  const error = el("p", { class: "alert", role: "alert" });
  const form = el("form", { class: "mode-key", "data-part": "task-model-key" }, [key, button, error]);
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const pasted = key.value.trim();
    setText(error, pasted === "" ? "Paste your Gemini key." : "");
    if (pasted === "") return key.focus();
    button.disabled = true;
    try {
      await store(pasted);
      key.value = "";
    } catch {
      setText(error, `Could not confirm that ${GEMINI_KEY} was saved. Check your system keychain and try again.`);
    } finally {
      button.disabled = false;
    }
  });
  return form;
}

/**
 * The modes to pick from. A realtime model is greyed out in Private mode and without its key; the core refuses it there
 * too. A change applies from the next task: a running task keeps its model.
 */
export async function createTaskModes({ api, settings, pick }: TaskModesDeps): Promise<TaskModes> {
  const platform = api.platform();
  const unchecked = el("p", { class: "alert", role: "alert" });
  let brains: Brains = { "qwen-omni": NOT_CHECKED, "gemini-live": NOT_CHECKED };

  const refresh = async (): Promise<void> => {
    try {
      brains = await api.brainStatus();
      setText(unchecked, "");
    } catch (error) {
      setText(unchecked, `Streaming and Qwen Omni: not checked (${error instanceof Error ? error.message : String(error)})`);
    }
    sync();
  };

  const keyField = geminiKeyField(async (key) => {
    await api.storeKey(GEMINI_KEY, key);
    await refresh();
  });
  const configured = modeRow("configured", "", []);
  const streaming = modeRow("gemini-live", "Streaming", [keyField]);
  streaming.name.after(el("span", { class: "mode-tag" }, ["Experimental"]));
  const qwen = modeRow("qwen-omni", "Qwen Omni (realtime)", []);
  const other = el("details", { class: "mode-other" }, [el("summary", { class: "hint" }, ["Another realtime model"]), qwen.node]);
  const saved = el("p", { class: "ok", role: "status", "data-part": "task-model-saved" });
  const note = el("p", { class: "hint", "data-part": "task-model-note" });
  setText(configured.hint, "The model you set below decides each step. More reliable, slower.");

  const syncBrain = (id: BrainId, { input, hint }: Row, now: Settings): void => {
    input.disabled = now.privateMode || !brains[id].available;
    setText(hint, brainHint(id, brains[id], now, platform));
  };

  const sync = (): void => {
    const now = settings();
    const inUse = effective(now);
    for (const { value, input } of [configured, streaming, qwen]) input.checked = value === inUse;
    setText(configured.name, configuredName(now.model));
    syncBrain("gemini-live", streaming, now);
    syncBrain("qwen-omni", qwen, now);
    if (inUse === "qwen-omni") other.open = true;
    setShown(keyField, asksForKey(brains["gemini-live"], now, platform));
    setText(note, noteFor(now));
  };

  const picked = async (value: TaskModel): Promise<void> => {
    setText(saved, "");
    const done = await pick(value);
    sync(); // after a refusal this shows the mode still in effect
    if (done) setText(saved, "Saved. It applies from the next task. If Cloud voice was on, turn it on again in the panel, or open the bar again.");
  };
  for (const { value, input } of [configured, streaming, qwen]) {
    input.addEventListener("change", () => input.checked && void picked(value));
  }

  await refresh();
  const group = el("div", { role: "radiogroup", "aria-label": "How tasks run" }, [configured.node, streaming.node, other]);
  return { node: el("section", {}, [el("h3", {}, ["How tasks run"]), group, unchecked, saved, note]), sync, refresh };
}
