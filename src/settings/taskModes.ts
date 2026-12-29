// How tasks run: the configured model decides each step, or a realtime model does.
import { isDemoModel, type ModelRef } from "../core/modelRef";
import { PROVIDER_LIST, type ProviderInfo } from "../core/providers";
import type { Platform } from "../core/shortcuts";
import { el, setShown, setText } from "../ui/dom";
import { CLOUD_SOURCES } from "../ui/voiceChecklist";
import { FULL_REACH, TALK_ONLY, type VoiceReach } from "../ui/voiceReach";
import type { BrainId, BrainStatus, Settings, SettingsApi, TaskModel } from "./api";
import { english, type SettingsCopy } from "./settingsCopy";

export interface TaskModesDeps {
  t?: SettingsCopy;
  api: Pick<SettingsApi, "brainStatus" | "storeKey" | "platform" | "voiceReach">;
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
export function configuredName({ provider }: ModelRef, t: SettingsCopy = english): string {
  const address = PROVIDER_LIST.find(({ id }) => id === provider)?.address;
  if (address === null) return t("Your model", "โมเดลบนเซิร์ฟเวอร์ของคุณ");
  if (address?.startsWith("http://localhost")) return t("Your model", "โมเดลในเครื่อง");
  return t("Cloud model", "โมเดลบนคลาวด์");
}

const effective = (settings: Settings): TaskModel => (settings.privateMode ? "configured" : settings.taskModel);

function spend({ capUsd }: BrainStatus, t: SettingsCopy): string {
  const cap = `$${capUsd.toFixed(2)}`;
  return t(
    `Actions stop at ${cap} until the agent restarts.`,
    `เมื่อใช้ครบ ${cap} โมเดลจะหยุดสั่งงานจนกว่าจะเริ่มเอเจนต์ใหม่`,
  );
}

function brainHint(id: BrainId, status: BrainStatus, settings: Settings, platform: Platform, t: SettingsCopy): string {
  if (id === "gemini-live" && platform === "linux") return t("Not available on Linux yet.", "ยังไม่รองรับ Linux");
  if (settings.privateMode) {
    return settings.taskModel === id
      ? t("Off in Private mode. It comes back when you turn Private mode off.", "พักโหมดนี้ไว้จนกว่าจะปิดโหมดส่วนตัว")
      : t("Off in Private mode.", "ใช้ไม่ได้ในโหมดส่วนตัว");
  }
  if (status === NOT_CHECKED) return "";
  if (id === "qwen-omni") {
    if (status.missing.length > 0) {
      const names = status.missing.join(", ");
      return t(`Needs ${names} set in your shell.`, `ตั้งค่าตัวแปรระบบ ${names} ก่อนใช้งาน`);
    }
    return t(
      "Alibaba Cloud Model Studio gets your request, window text and screenshots. Billed to your DashScope key.",
      "ส่งคำสั่ง ข้อความและภาพหน้าต่างแอปไปยัง Alibaba Cloud Model Studio คิดค่าบริการผ่านคีย์ DashScope",
    ) + " " + spend(status, t);
  }
  // On Windows it opens a session for each step, so it is not known to be faster there.
  const what = platform === "windows"
    ? t("It may get steps wrong. Voice and tasks have a session each.", "อาจทำผิดขั้นตอน เสียงและงานใช้คนละเซสชัน")
    : t("Faster, but it may get steps wrong.", "ตอบสนองเร็วขึ้น แต่อาจทำผิดขั้นตอน");
  const details = status.missing.length > 0 ? t(
    `Needs a Gemini API key. Get one at ${GOOGLE.keyPage}.`,
    `ต้องใช้คีย์ Gemini API สร้างได้ที่ ${GOOGLE.keyPage}`,
  ) : t(
    "Google gets your request, window text and screenshots. Billed to your Gemini key.",
    "ส่งคำสั่ง ข้อความและภาพหน้าต่างแอปไปยัง Google คิดค่าบริการผ่านคีย์ Gemini",
  ) + " " + spend(status, t);
  return `${what} ${details}`;
}

/** Whether to ask for the Gemini key: it is missing, and Streaming could be picked with it. */
const asksForKey = ({ missing }: BrainStatus, settings: Settings, platform: Platform): boolean =>
  platform !== "linux" && !settings.privateMode && missing.length > 0;

/** What the person has to know beside the pick: that Demo ignores it, or how to talk to Streaming. */
function noteFor(settings: Settings, reach: VoiceReach, platform: Platform, t: SettingsCopy): string {
  if (isDemoModel(settings.model)) return t(
    "Demo is on, so a scripted task plays in any mode.",
    "เปิดโหมดสาธิตอยู่ ทุกตัวเลือกจะแสดงงานตัวอย่างเดียวกัน",
  );
  if (effective(settings) !== "gemini-live") return "";
  switch (settings.voiceSource) {
    case null:
    case "gemini":
    case "dictation":
      if (!reach.tasks) return t("Type a task now.", "พิมพ์สั่งงานได้ทันที");
      return t(
        "Type a task now. For voice, turn on Gemini under Voice in the panel.",
        "พิมพ์สั่งงานได้ทันที หากต้องการพูด ให้เปิด Gemini ในเมนู Voice ของแผง Vayun",
      );
    default: {
      const maker = CLOUD_SOURCES[settings.voiceSource].maker;
      // On Windows voice and tasks have a session each, also with Gemini.
      if (platform === "windows") {
        return t(`Your voice goes to ${maker} and your tasks to Google.`, `ส่งเสียงไปยัง ${maker} และส่งงานไปยัง Google`);
      }
      return t(
        `Your voice goes to ${maker} and your tasks to Google. Select Gemini under Voice to use one session for both.`,
        `ส่งเสียงไปยัง ${maker} และส่งงานไปยัง Google เลือก Gemini ในเมนู Voice เพื่อใช้ทั้งสองอย่างในเซสชันเดียว`,
      );
    }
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
function geminiKeyField(t: SettingsCopy, store: (key: string) => Promise<void>): HTMLElement {
  const key = el("input", {
    type: "password", spellcheck: "false", autocomplete: "off",
    placeholder: t("Paste your Gemini key", "วางคีย์ Gemini"),
    "aria-label": t("Gemini API key", "คีย์ API ของ Gemini"),
  });
  const button = el("button", { type: "submit", class: "btn" }, [t("Save key", "บันทึกคีย์")]);
  const error = el("p", { class: "alert", role: "alert" });
  const form = el("form", { class: "mode-key", "data-part": "task-model-key" }, [key, button, error]);
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const pasted = key.value.trim();
    setText(error, pasted === "" ? t("Paste your Gemini key.", "วางคีย์ Gemini") : "");
    if (pasted === "") return key.focus();
    button.disabled = true;
    try {
      await store(pasted);
      key.value = "";
    } catch {
      setText(error, t(
        `Could not confirm that ${GEMINI_KEY} was saved. Check your system keychain and try again.`,
        `ยืนยันไม่ได้ว่าบันทึก ${GEMINI_KEY} แล้ว ตรวจสอบที่เก็บคีย์ของเครื่องแล้วลองอีกครั้ง`,
      ));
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
export async function createTaskModes({ api, settings, pick, t = english }: TaskModesDeps): Promise<TaskModes> {
  const platform = api.platform();
  const unchecked = el("p", { class: "alert", role: "alert" });
  let brains: Brains = { "qwen-omni": NOT_CHECKED, "gemini-live": NOT_CHECKED };
  let reach = platform === "windows" ? TALK_ONLY : FULL_REACH;

  const askVoice = async (): Promise<void> => {
    reach = await api.voiceReach(settings().voiceSource).catch(() => TALK_ONLY);
    sync();
  };

  const refresh = async (): Promise<void> => {
    if (platform === "windows") void askVoice();
    try {
      brains = await api.brainStatus();
      setText(unchecked, "");
    } catch {
      setText(unchecked, t("Could not check Gemini Live and Qwen Omni. Try again.", "ตรวจสอบ Gemini Live และ Qwen Omni ไม่ได้ ลองอีกครั้ง"));
    }
    sync();
  };

  const keyField = geminiKeyField(t, async (key) => {
    await api.storeKey(GEMINI_KEY, key);
    await refresh();
  });
  const configured = modeRow("configured", "", []);
  const streaming = modeRow("gemini-live", t("Gemini Live (Streaming)", "Gemini Live (สตรีมมิง)"), [keyField]);
  streaming.name.after(el("span", { class: "mode-tag" }, [t("Experimental", "ทดลอง")]));
  const qwen = modeRow("qwen-omni", t("Qwen Omni (realtime)", "Qwen Omni (เรียลไทม์)"), []);
  const other = el("details", { class: "mode-other" }, [
    el("summary", { class: "hint" }, [t("More options · Qwen Omni", "ตัวเลือกเพิ่มเติม · Qwen Omni")]), qwen.node,
  ]);
  const saved = el("p", { class: "ok", role: "status", "data-part": "task-model-saved" });
  const note = el("p", { class: "hint", "data-part": "task-model-note" });
  setText(configured.hint, t(
    "The model you set below plans each step. Usually slower and more reliable.",
    "ใช้โมเดลที่ตั้งค่าไว้ด้านล่างวางแผนทีละขั้น โดยทั่วไปจะช้ากว่าแต่แม่นยำกว่า",
  ));

  const syncBrain = (id: BrainId, { input, hint }: Row, now: Settings): void => {
    input.disabled = now.privateMode || !brains[id].available;
    setText(hint, brainHint(id, brains[id], now, platform, t));
  };

  const sync = (): void => {
    const now = settings();
    const inUse = effective(now);
    for (const { value, input } of [configured, streaming, qwen]) input.checked = value === inUse;
    setText(configured.name, configuredName(now.model, t));
    syncBrain("gemini-live", streaming, now);
    syncBrain("qwen-omni", qwen, now);
    if (inUse === "qwen-omni") other.open = true;
    setShown(keyField, asksForKey(brains["gemini-live"], now, platform));
    setText(note, noteFor(now, reach, platform, t));
  };

  const picked = async (value: TaskModel): Promise<void> => {
    setText(saved, "");
    const done = await pick(value);
    sync(); // after a refusal this shows the mode still in effect
    if (done) setText(saved, t(
      "Saved. It applies from the next task. If you used cloud voice, turn it back on or reopen the bar.",
      "บันทึกแล้ว มีผลตั้งแต่งานถัดไป หากใช้เสียงผ่านคลาวด์ ให้เปิดเสียงหรือเปิดแถบ Vayun อีกครั้ง",
    ));
  };
  for (const { value, input } of [configured, streaming, qwen]) {
    input.addEventListener("change", () => input.checked && void picked(value));
  }

  await refresh();
  const title = t("How Vayun runs tasks", "วิธีทำงานของ Vayun");
  const group = el("div", { role: "radiogroup", "aria-label": title }, [configured.node, streaming.node, other]);
  return { node: el("section", {}, [el("h2", {}, [title]), group, unchecked, saved, note]), sync, refresh };
}
