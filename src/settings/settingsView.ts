import { historyMeta, inSentenceCase } from "../core/format";
import { DEMO_MODEL, formatModelRef, isDemoModel } from "../core/modelRef";
import { ACTIONS, findClashes, isGlobal, keysLabel, keysOf, type Action, type Bindings, type Platform } from "../core/shortcuts";
import { el } from "../ui/dom";
import { english, rememberLanguage, settingsLanguage, thai, type SettingsCopy } from "./settingsCopy";
import { isPane, pageName, settingsIcon, settingsNavigation, type Pane } from "./settingsNavigation";
import { VOICE_UNAVAILABLE } from "../ui/voice";
import type { HistoryItem, Language, Settings, SettingsApi, UpdateStatus } from "./api";
import { decisionPicker } from "./decisionPicker";
import { createModelPicker, whileLocked } from "./modelPicker";
import { notesPane } from "./notesPane";
import { configuredName, createTaskModes } from "./taskModes";
import { withinReach } from "./voiceSwitches";

export interface SettingsView {
  /** Settings another window saved: later changes here are made on top of them. */
  update(next: Settings): void;
  show(pane: string): Promise<void>;
}

function group(title: string, ...children: HTMLElement[]): HTMLElement {
  return el("section", { class: "settings-group" }, [el("h2", {}, [title]), ...children]);
}

const actionNames = (t: SettingsCopy): Record<Action, string> => ({
  toggle: t("Open or close", "เปิดหรือปิดแถบ"),
  pause: t("Pause or resume", "หยุดชั่วคราวหรือทำต่อ"),
  mic: t("Microphone", "ไมโครโฟน"),
  modeAct: t("Act mode", "โหมดลงมือทำ"),
  modeDry: t("Dry run mode", "โหมดจำลอง"),
  modeGuide: t("Guide mode", "โหมดแนะนำ"),
  modeBackground: t("Background mode", "โหมดเบื้องหลัง"),
  allow: t("Allow a confirmation", "อนุญาต"),
  skip: t("Skip a confirmation", "ข้ามขั้นตอน"),
  rerun: t("Run again", "ทำซ้ำ"),
  history: t("History", "ประวัติงาน"),
  settings: t("Settings", "ตั้งค่า"),
});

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

const alert = (message: string): HTMLElement => el("p", { role: "alert", class: "alert" }, [message]);

function field(label: string, control: HTMLElement, hint = ""): HTMLElement {
  const parts: (Node | string)[] = [el("span", { class: "label" }, [label]), control];
  if (hint !== "") parts.push(el("span", { class: "hint" }, [hint]));
  return el("label", { class: control.getAttribute("type") === "checkbox" ? "field-row setting-toggle" : "field-row" }, parts);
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
function updateLine(t: SettingsCopy, status: UpdateStatus, download: () => Promise<void>): HTMLElement {
  const line = el("div", { "data-part": "update" }, [el("p", {}, [`Vayun ${status.current}`])]);
  if (status.available === null) return line;
  const button = el("button", { type: "button", class: "btn primary" }, [t("Download", "ดาวน์โหลด")]);
  button.addEventListener("click", () => {
    line.querySelector("[role=alert]")?.remove();
    download().catch((error: unknown) => line.append(alert(error instanceof Error ? error.message : String(error))));
  });
  line.append(el("p", { class: "ok" }, [t(`Update available: ${status.available.version}`, `มีเวอร์ชันใหม่ ${status.available.version}`)]), button);
  return line;
}

/** An action whose default keys you gave to another action: it has none until you set some. */
const NOT_SET = "Not set (its key is taken)";

/** Why these keys cannot be bound to the action, or `null` when they can. */
function refusal(t: SettingsCopy, action: Action, keys: string, bindings: Bindings, platform: Platform): string | null {
  if (isGlobal(action) && !keys.includes("+")) return t("The open shortcut needs Ctrl, ⌥, ⇧ or ⌘ with the key.", "กด Ctrl, ⌥, ⇧ หรือ ⌘ ค้างไว้พร้อมปุ่มอื่นเพื่อเปิดแถบ");
  const clash = findClashes({ ...bindings, [action]: keys })[0];
  if (clash === undefined) return null;
  const keysText = keysLabel(clash.keys, platform);
  const names = clash.actions.map((a) => actionNames(t)[a]).join(t(" and ", " และ "));
  return t(`${keysText} is used by ${names}`, `${keysText} ใช้ซ้ำกันในคำสั่ง ${names}`);
}

/** A button that shows an action's keys; click it, then press new keys. Esc cancels. */
function keyRecorder(t: SettingsCopy, action: Action, shown: string, pressed: (keys: string) => void): HTMLButtonElement {
  const button = el("button", { type: "button", class: "btn key-recorder", "data-action": action }, [shown]);
  let recording = false;
  const showKeys = (text: string, listening: boolean): void => {
    recording = listening;
    button.textContent = text;
  };
  button.addEventListener("click", () => showKeys(t("Press keys…", "กดปุ่มใหม่…"), true));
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
  t: SettingsCopy,
  action: Action,
  shown: string,
  changed: boolean,
  note: string | null,
  record: (action: Action, keys: string) => void,
  reset: (action: Action) => void,
): HTMLElement {
  const parts: HTMLElement[] = [el("span", { class: "label" }, [actionNames(t)[action]]), keyRecorder(t, action, shown, (keys) => record(action, keys))];
  if (changed) {
    const button = el("button", { type: "button", class: "btn link" }, [t("Reset", "คืนค่า")]);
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
function privateModeRows(t: SettingsCopy, deps: PrivateModeDeps): HTMLElement[] {
  const input = el("input", { type: "checkbox" });
  input.checked = deps.settings.privateMode;
  input.addEventListener("change", async () => {
    if (await deps.change({ privateMode: input.checked })) deps.reshow();
    else input.checked = deps.settings.privateMode;
  });
  const row = field(t("Private mode", "โหมดส่วนตัว"), input, t("Vayun sees and controls only the app you pick. Nothing is written to History.", "จำกัดการดูและควบคุมไว้ที่แอปเดียว งดบันทึกประวัติและหยุดใช้โมเดลช่วยตัดสินใจ"));
  if (!deps.settings.privateMode) return [row];
  const choose = (app: string | null): void => void deps.change({ privateApp: app });
  return [row, sharedAppField(t, deps.settings.privateApp, deps.running(), choose, deps.failed)];
}

/** The running apps to share, with the app picked earlier on top when it is not running now. */
function sharedAppField(
  t: SettingsCopy,
  picked: string | null,
  running: Promise<string[]>,
  choose: (app: string | null) => void,
  failed: (message: string) => void,
): HTMLElement {
  const select = el("select");
  const fill = (apps: string[]): void => {
    const names = picked === null || apps.includes(picked) ? apps : [picked, ...apps];
    select.replaceChildren(el("option", { value: "" }, [t("Pick an app…", "เลือกแอป…")]), ...names.map((name) => el("option", { value: name }, [name])));
    select.value = picked === null ? "" : picked;
  };
  fill([]);
  running.then(fill, (error: unknown) => failed(messageOf(error)));
  select.addEventListener("change", () => choose(select.value === "" ? null : select.value));
  return field(t("Shared app", "แอปที่อนุญาต"), select, t("Choose a running app. Vayun blocks access to other apps and the full screen.", "เลือกแอปที่เปิดอยู่ Vayun จะปฏิเสธขั้นตอนที่ขอเปิดดูทั้งหน้าจอหรือแอปอื่น"));
}

/**
 * The Settings window. It reads and writes through the api and holds no rules of its own beyond checking input.
 * `voice` says whether speech recognition exists here; without it the mic switch is greyed out and the mic shortcut says why
 * (`voiceWhy`, when known).
 */
export async function createSettingsView(root: HTMLElement, api: SettingsApi, initial: string, voice: boolean, voiceWhy?: string): Promise<SettingsView> {
  let settings = await api.load();
  let language = settingsLanguage(settings.language);
  let t = language === "th" ? thai : english;
  const resolve = (name: string): Pane => isPane(name) ? name : name === "start" && settings.mcpEnabled ? "mcp" : "models";
  let pane = resolve(initial);
  const body = el("section", { class: "pane", "aria-labelledby": "settings-title" });
  const shell = el("div", { class: "settings", lang: language });
  let nav = settingsNavigation(t, (page) => void show(page));
  shell.append(nav.sidebar, body);
  root.replaceChildren(shell);
  const jump = (page: Pane, hint: string) => {
    const button = el("button", { type: "button", class: "settings-jump" }, [
      settingsIcon(page), el("span", {}, [el("strong", {}, [pageName(page, t)]), el("span", { class: "hint" }, [hint])]), settingsIcon("next"),
    ]);
    button.addEventListener("click", () => void show(page));
    return button;
  };

  /** Removes the page's own message: the model form keeps its own. */
  const clearAlert = (page: HTMLElement): void => page.querySelector(":scope > [role=alert]")?.remove();

  /** Shows on the open Models page the mode and model in use, and whether Demo is on. */
  let syncModels = (): void => {};
  /** Looks again, on the open Models page, which modes can be picked: a key may have been saved elsewhere. */
  let refreshModes = async (): Promise<void> => {};

  // Every save replaces the whole file. Build the snapshot at the front of one queue, even
  // across panes, so a model edit cannot undo a pending change to screenshot permission.
  let pending: Promise<void> | undefined;
  const write = (patch: Partial<Settings>): Promise<void> => {
    const persist = async () => {
      try {
        await api.save({ ...settings, ...patch });
        settings = { ...settings, ...patch };
      } catch (error) {
        // The file may have been saved even if the running bridge could not receive the new switches.
        settings = await api.load().catch(() => settings);
        throw error;
      }
    };
    const saved = pending ? pending.then(persist) : persist();
    const done = () => { if (pending === queued) pending = undefined; };
    const queued = saved.then(done, done);
    pending = queued;
    return saved;
  };
  const save = async (patch: Partial<Settings>, where: HTMLElement): Promise<boolean> => {
    clearAlert(where);
    try {
      await write(patch);
      return true;
    } catch (error) {
      where.append(alert(messageOf(error)));
      return false;
    }
  };

  type Switch = "showMascot" | "confirmRisky" | "confirmAll" | "pauseOnInput" | "backgroundInput" | "pixelsOnly" | "voiceApprovals" | "earlyStart" |
    "keepHistory" | "mcpEnabled" | "mcpApprovals" | "localDecisionModel" | "micOn" | "showShortcutHints" | "checkUpdates";
  const toggle = (label: string, key: Switch, hint: string, where: HTMLElement) => {
    const input = el("input", { type: "checkbox" });
    input.checked = settings[key];
    let latest = 0;
    input.addEventListener("change", () => {
      const checked = input.checked;
      const edit = ++latest;
      clearAlert(where);
      void write({ [key]: checked }).catch((error: unknown) => {
        if (edit === latest) input.checked = settings[key];
        where.append(alert(messageOf(error)));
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
  /** The agent of the native Windows app asks before every step and reads neither confirmation switch. Its Demo does. */
  const alwaysAsks = (): boolean => api.native() && !isDemoModel(settings.model);
  const confirmSwitch = (label: string, key: "confirmRisky" | "confirmAll", hint: string, where: HTMLElement) => {
    if (!alwaysAsks()) return toggle(label, key, hint, where);
    const input = el("input", { type: "checkbox" });
    input.checked = true;
    input.disabled = true;
    return field(label, input);
  };
  const voiceUnavailable = () => voiceWhy ?? t(`${VOICE_UNAVAILABLE}.`, "อุปกรณ์นี้ยังใช้งานเสียงไม่ได้");

  /** Filled in when the check answers, a few seconds later; the pane is usable meanwhile. */
  const localModelLine = (): HTMLElement => {
    const line = el("div", { "data-part": "local-model" }, [el("p", { class: "hint" }, [t("Checking…", "กำลังตรวจสอบ…")])]);
    api.localModelStatus().then(
      (found) => {
        const parts = [el("p", { class: found.status === "ok" ? "ok" : "warn" }, [found.text])];
        if (found.fix !== null) parts.push(el("p", { class: "hint" }, [found.fix]));
        line.replaceChildren(...parts);
      },
      (error: unknown) => line.replaceChildren(el("p", { class: "warn" }, [t(`Fast local model: not checked (${messageOf(error)})`, `ตรวจสอบโมเดลในเครื่องไม่ได้ (${messageOf(error)})`)])),
    );
    return line;
  };

  /** The Start at login switch. The system's login item is its only state, so it asks the system each time it is drawn. */
  const startAtLoginRow = async (where: HTMLElement): Promise<HTMLElement> => {
    const label = t("Start at login", "เปิดเมื่อเข้าสู่ระบบ");
    const row = el("div", { "data-part": "start-at-login" });
    /** Draws what the system says and returns it, or null when the system cannot be read. */
    const fill = async (): Promise<boolean | null> => {
      let on: boolean;
      try {
        on = await api.startAtLogin();
      } catch (error) {
        row.replaceChildren(unavailableToggle(label, t(`Not available: ${messageOf(error)}`, `ใช้งานไม่ได้ ${messageOf(error)}`)));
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
          where.append(alert(t(`The system did not change Start at login. It is still ${now ? "on" : "off"}.`, `เปลี่ยนค่าไม่ได้ ระบบยัง${now ? "เปิด" : "ปิด"}การเริ่มอัตโนมัติอยู่`)));
        }
      });
      row.replaceChildren(field(label, input, t("Opens Vayun when you sign in. The microphone stays off and no task starts.", "เปิดเฉพาะแอป ไมโครโฟนยังปิดอยู่และยังไม่เริ่มงาน")));
      return on;
    };
    await fill();
    return row;
  };

  const panes: Record<Pane, (into: HTMLElement) => Promise<void>> = {
    async models(into) {
      const demoOn = el("p", { class: "ok" }, [t("Demo is on. Save a model to turn it off.", "กำลังใช้โหมดสาธิต บันทึกโมเดลเพื่อเริ่มใช้งานจริง")]);
      const demo = el("button", { type: "button", class: "btn" }, [t("Use Demo", "ใช้โหมดสาธิต")]);
      const modes = await createTaskModes({
        api, t,
        settings: () => settings,
        pick: (taskModel) => save({ taskModel }, into),
      });
      if (!body.contains(into)) return;
      refreshModes = () => modes.refresh();
      const heading = el("h3");
      syncModels = () => {
        modes.sync();
        heading.textContent = configuredName(settings.model, t);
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
            await write(change);
            syncModels();
            clearAlert(into);
          },
        },
        {
          inUse: settings, t,
          saveLabel: t("Save", "บันทึกโมเดล"),
          actions: [demo],
          saved: ({ model }) => {
            saved.textContent = t(`Saved ${formatModelRef(model)}. It applies from the next task.`, `บันทึก ${formatModelRef(model)} แล้ว จะเริ่มใช้ในงานถัดไป`);
          },
        },
      );
      picker.addEventListener("input", () => (saved.textContent = ""));
      demo.addEventListener("click", async () => {
        if (await whileLocked(demo, () => save({ model: DEMO_MODEL }, into))) await show("models");
      });
      syncModels();
      modes.node.classList.add("settings-group");
      into.append(
        modes.node,
        el("section", { class: "settings-group" }, [
          heading, demoOn, picker, saved,
          el("p", { class: "hint" }, [t("Demo plays a script. No model runs, no data is sent and nothing is clicked or typed.",
            "โหมดสาธิตเล่นตัวอย่างในเครื่อง ไม่เรียกโมเดล ไม่ส่งข้อมูล ไม่คลิกหรือพิมพ์จริง")]),
        ]),
        group(t("Fast local model", "โมเดลความเร็วสูงในเครื่อง"), localModelLine()),
      );
    },
    async appearance(into) {
      const micLabel = t("Microphone on when the bar opens", "เปิดไมโครโฟนเมื่อเปิดแถบ");
      const language = el("select", { name: "language" });
      language.replaceChildren(...LANGUAGES.map(([value, label]) => el("option", { value }, [value === "auto" ? t("Automatic", "อัตโนมัติ") : label])));
      language.value = settings.language ?? "auto";
      language.addEventListener("change", async () => {
        if (!(await save({ language: language.value as Language }, into))) language.value = settings.language ?? "auto";
      });
      const mac = api.platform() === "mac";
      into.append(
        group(t("Overlay", "แถบควบคุม"),
          toggle(t("Show mascot", "แสดงตัวละคร"), "showMascot",
            t("Click to open the bar, drag to move, or right-click to hide until the next start. Switch off and on to restore it.",
              "คลิกเพื่อเปิดแถบ ลากเพื่อย้าย คลิกขวาเพื่อซ่อนจนกว่าจะเปิดแอปใหม่ หรือปิดแล้วเปิดสวิตช์นี้เพื่อเรียกกลับ"), into),
          segments("appearance", t("Bar position", "ตำแหน่งแถบ"), [
            ["pill", t("Top of screen", "ด้านบนจอ")],
            ["popover", mac ? t("Under the menu bar icon", "ใต้ไอคอนเมนู") : t("By the tray icon", "ใกล้ไอคอนถาดระบบ")],
          ], settings.appearance, (appearance) => void save({ appearance }, into),
            api.platform() === "linux" ? t("On Linux the bar opens at the top of the screen either way.", "บน Linux แถบจะเปิดที่ด้านบนจอเสมอ") : ""),
          segments("defaultView", t("While a task runs", "ระหว่างทำงาน"),
            [["pill", t("Current step", "ขั้นตอนปัจจุบัน")], ["panel", t("All steps", "ทุกขั้นตอน")]], settings.defaultView,
            (defaultView) => void save({ defaultView }, into),
            t("Applies to the next task you send. Use the open shortcut to see all steps now.", "เริ่มใช้งานถัดไป กดแป้นลัดเปิดแถบเพื่อดูทุกขั้นตอนตอนนี้")),
        ),
        group(t("Speech and replies", "เสียงและภาษาที่ใช้สั่งงาน"),
          field(t("My language", "ภาษาของงาน"), language,
            t("Vayun listens and replies in this language. Automatic uses your speech and text. Restart cloud voice to apply a change.",
              "ใช้ฟังคำสั่งและตอบกลับ เลือกอัตโนมัติเพื่อเดาจากเสียงและข้อความ หากใช้เสียงบนคลาวด์ ให้ปิดแล้วเปิดเสียงใหม่")),
          voice ? toggle(micLabel, "micOn", t("You can always type instead.", "ยังพิมพ์คำสั่งได้ตลอด"), into) : unavailableToggle(micLabel, voiceUnavailable()),
        ),
        group(t("Startup", "เมื่อเปิดเครื่อง"), await startAtLoginRow(into)),
      );
    },
    async shortcuts(into) {
      const bindings = (await api.bindings()) as Bindings;
      const platform = api.platform();
      const store = async (shortcuts: Record<string, string>): Promise<void> => {
        if (await save({ shortcuts }, into)) await show("shortcuts");
      };
      const record = (action: Action, pressed: string): void => {
        into.querySelector("[role=alert]")?.remove();
        const refused = refusal(t, action, pressed, bindings, platform);
        if (refused !== null) return void into.append(alert(refused));
        void store({ ...settings.shortcuts, [action]: pressed });
      };
      const reset = (action: Action): void => {
        const { [action]: _dropped, ...rest } = settings.shortcuts;
        void store(rest);
      };
      const row = (action: Action): HTMLElement =>
        shortcutRow(
          t, action,
          bindings[action] === "" ? t(NOT_SET, "ยังไม่ได้ตั้งค่า") : keysLabel(bindings[action], platform),
          action in settings.shortcuts,
          action === "mic" && !voice ? voiceUnavailable() : null,
          record,
          reset,
        );
      into.append(
        el("section", { class: "settings-group" }, [
          el("h3", {}, [t("Anywhere", "ใช้ได้ทุกที่")]),
          ...ACTIONS.filter(isGlobal).map(row),
          el("p", { class: "hint" }, [t("Stop: Esc Esc (press Esc twice within a second). This shortcut is fixed.", "กด Esc สองครั้งภายในหนึ่งวินาทีเพื่อหยุดงานทันที เปลี่ยนปุ่มนี้ไม่ได้")]),
        ]),
        el("section", { class: "settings-group" }, [
          el("h3", {}, [t("In the panel", "เมื่อใช้งานแผงควบคุม")]),
          ...ACTIONS.filter((action) => !isGlobal(action)).map(row),
          toggle(t("Show shortcuts on buttons", "แสดงแป้นลัดบนปุ่ม"), "showShortcutHints", t("Each button in the overlay shows its key.", "แสดงปุ่มที่กดได้บนแถบควบคุม"), into),
        ]),
      );
    },
    async privacy(into) {
      const controls = group(t("When to ask", "จังหวะที่ต้องขออนุญาต"),
        confirmSwitch(t("Ask before sending, deleting or paying", "ถามก่อนส่ง ลบ หรือชำระเงิน"), "confirmRisky",
          t("Detection is best effort. Vayun checks the step description and may miss a risk.", "ตรวจจากคำอธิบายขั้นตอน จึงอาจตรวจไม่พบความเสี่ยงบางอย่าง"), into),
        confirmSwitch(t("Ask before every click or keystroke", "ถามก่อนคลิกหรือพิมพ์ทุกขั้นตอน"), "confirmAll",
          t("Review every step that changes something, including low-risk actions.", "ให้คุณตรวจก่อนลงมือทุกครั้ง รวมถึงขั้นตอนที่ความเสี่ยงต่ำ"), into),
        ...(alwaysAsks() ? [el("p", { class: "hint", "data-part": "always-asks" }, [
          t("This app asks before every step. Both stay on. You can change them for the Demo only.",
            "แอปนี้ถามก่อนทุกขั้นตอน ทั้งสองข้อจึงเปิดไว้เสมอ เปลี่ยนได้เฉพาะในโหมดสาธิต"),
        ])] : []),
      );
      const input = group(t("Mouse and keyboard", "เมาส์และคีย์บอร์ด"),
        toggle(t("Pause when I use the mouse or keyboard", "พักงานเมื่อฉันขยับเมาส์หรือพิมพ์"), "pauseOnInput",
          t("In Act mode only, your input pauses Vayun before it clicks or types. In Background mode this applies only when a step takes over your controls.",
            "โหมดลงมือทำจะพักก่อนคลิกหรือพิมพ์ถ้าคุณกำลังใช้เครื่อง โหมดเบื้องหลังจะพักเฉพาะขั้นตอนที่ใช้เมาส์หรือคีย์บอร์ดร่วมกับคุณ"), into),
      );
      if (api.platform() === "windows") input.append(
        toggle(t("Send input directly to controls (Windows)", "คลิกและพิมพ์ตรงไปที่หน้าต่าง (Windows)"), "backgroundInput",
          t("Works in supported apps. Windows can still come forward. Your pause setting still applies in Act mode.",
            "ใช้ได้กับบางแอป หน้าต่างอาจเลื่อนมาด้านหน้า การพักงานในโหมดลงมือทำยังมีผล"), into),
      );
      const cloudVoice = {
        approvals: toggle(t("Approve confirmations by voice", "ยืนยันด้วยเสียง"), "voiceApprovals",
          t("Say “yes” or “确认” to approve, “no” or “不要” to decline. “Okay” and “好的” leave the question open. Voice can mishear you and cannot identify speakers. A question with a picture or a longer text must be read in the panel first. Restart cloud voice to apply.",
            "พูด “yes” หรือ “确认” เพื่ออนุญาต และ “no” หรือ “不要” เพื่อปฏิเสธ “Okay” และ “好的” ไม่มีผล ระบบอาจฟังผิดและแยกผู้พูดไม่ได้ คำถามที่มีภาพหรือข้อความยาวต้องอ่านในแผงก่อน มีผลเมื่อเปิดเสียงบนคลาวด์ครั้งต่อไป"), into),
        early: toggle(t("Start while I am still speaking (experimental)", "เริ่มทำก่อนฉันพูดจบ (ทดลอง)"), "earlyStart",
          api.platform() === "windows"
            ? t("Vayun gets the task ready from half-heard words. Your task model gets nothing before you finish the sentence. If cloud voice was on, turn it on again.",
              "Vayun เตรียมงานจากคำที่ได้ยินก่อนคุณพูดจบ โมเดลที่ทำงานจะยังไม่ได้รับอะไรจนกว่าคุณจะพูดจบประโยค ถ้าเปิดเสียงบนคลาวด์อยู่ ให้ปิดแล้วเปิดใหม่")
            : t("Vayun can act on half-heard words and send nearby speech to your provider. Applies to the next task. If cloud voice was on, turn it on again.",
              "อาจคลิกหรือพิมพ์จากคำสั่งที่ได้ยินไม่ครบ และส่งเสียงคนรอบข้างให้ผู้ให้บริการ เริ่มใช้งานถัดไป ถ้าเปิดเสียงบนคลาวด์อยู่ ให้ปิดแล้วเปิดใหม่"), into),
      };
      // The core refuses it in a build that cannot keep the promise.
      const pixels = api.platform() !== "windows" ? [] : [
        toggle(t("Visible pixels only (Windows)", "ใช้เฉพาะภาพที่มองเห็น (Windows)"), "pixelsOnly",
          t("Vayun works from pictures of the window in front and never asks Windows for an app's buttons, fields or text. While this is on there is no Background mode, no direct input to controls, no button names or states, and no pasting into most apps. Vayun often cannot recognize a password field, so look at the cursor before you allow typing. Changing this ends a running task.",
            "Vayun ทำงานจากภาพของหน้าต่างด้านหน้าเท่านั้น และไม่ขอปุ่ม ช่องกรอก หรือข้อความของแอปจาก Windows ระหว่างที่เปิดอยู่จะไม่มีโหมดเบื้องหลัง การคลิกและพิมพ์ตรงไปที่หน้าต่าง ชื่อหรือสถานะของปุ่ม และการวางข้อความในแอปส่วนใหญ่ ระบบมักแยกช่องรหัสผ่านไม่ได้ จึงควรดูตำแหน่งเคอร์เซอร์ก่อนอนุญาตให้พิมพ์ เมื่อเปลี่ยนค่านี้ งานที่ทำอยู่จะหยุด"), into),
      ];
      into.append(controls, input,
        group(t("App access and history", "ขอบเขตแอปและประวัติ"),
          ...privateModeRows(t, {
            settings,
            running: () => api.runningApps(),
            change: (patch) => save(patch, into),
            reshow: () => { if (body.contains(into)) void show("privacy"); },
            failed: (message) => into.append(alert(message)),
          }),
          ...pixels,
          toggle(t("Keep history", "เก็บประวัติงาน"), "keepHistory", t("Saves your request and the result, without screenshots. Private mode always skips history.",
            "บันทึกคำสั่งและผลลัพธ์โดยไม่เก็บภาพหน้าจอ โหมดส่วนตัวจะไม่บันทึกประวัติ"), into),
        ),
        withinReach(group(t("Cloud voice", "สั่งงานด้วยเสียงบนคลาวด์"), cloudVoice.approvals, cloudVoice.early), [
          { row: cloudVoice.approvals, on: settings.voiceApprovals, needs: "tasks" },
          { row: cloudVoice.early, on: settings.earlyStart, needs: "early" },
        ], { api, settings, t }),
        jump("mcp", t("Choose where to answer approval requests.", "เลือกว่าจะตอบคำขออนุญาตที่ไหน")),
      );
    },
    async mcp(into) {
      into.append(
        group(t("Connection", "การเชื่อมต่อ"),
          toggle(t("Let other agents use Vayun (MCP)", "รับงานจากแอปอื่นผ่าน MCP"), "mcpEnabled",
            t("Enable access for trusted clients configured to use Vayun, such as Codex, Claude Code or Cursor. Each client needs its own MCP setup.",
              "เพิ่ม Vayun ใน Codex, Claude Code, Cursor หรือแอปที่รองรับ MCP ผ่าน stdio เลือกเฉพาะแอปที่คุณไว้ใจ"), into),
        ),
        group(t("Where to approve actions", "ที่แสดงคำขออนุญาต"),
          toggle(t("Ask in my MCP client first", "ถามในแอปที่สั่งงานก่อน"), "mcpApprovals",
            t("Use only with a trusted client. Codex or another client can ask you first. Vayun asks here if the client cannot show forms, a picture needs review or Private mode is on. Turn off to always answer here.",
              "ให้แอปที่ไว้ใจถามแทนได้ ถ้าแอปถามไม่ได้ ต้องตรวจภาพ หรือใช้โหมดส่วนตัว Vayun จะถามเอง ปิดสวิตช์นี้เพื่อให้ถามใน Vayun ทุกครั้ง"), into),
        ),
        jump("decision", t("Set up a helper, test an API key or choose what to share.", "เลือกตัวช่วย ทดสอบคีย์ API และกำหนดสิทธิ์ส่งภาพ")),
        jump("privacy", t("Choose which actions need approval or pause when you take over.", "เลือกขั้นตอนที่ต้องยืนยันและตั้งค่าพักงานเมื่อคุณใช้เครื่อง")),
      );
    },
    async decision(into) {
      into.append(decisionPicker({
        api, t,
        settings: () => settings,
        toggle: (label, hint) => toggle(label, "localDecisionModel", hint, into),
        apply: (patch) => save(patch, into),
      }));
      if (!settings.mcpEnabled) into.append(jump("mcp", t("MCP is off. Enable it to run plans from a client.", "MCP ปิดอยู่ เปิดเพื่อรับแผนงานจากไคลเอนต์")));
    },
    notes: (into) => notesPane(into, api, t),
    async history(into) {
      const list = el("ul", { "data-part": "history", class: "history" });
      const fill = (entries: HistoryItem[]) => {
        if (entries.length === 0) return list.replaceChildren(el("li", { class: "empty" }, [t("No tasks yet.", "ยังไม่มีประวัติงาน")]));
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
      const clear = el("button", { type: "button", class: "btn" }, [t("Clear history", "ล้างประวัติ")]);
      clear.addEventListener("click", async () => {
        await api.clearHistory();
        fill([]);
      });
      fill(await api.history());
      into.append(list, clear);
    },
    async updates(into) {
      into.append(
        group(t("Installed version", "เวอร์ชันที่ติดตั้ง"), updateLine(t, await api.updateStatus(), () => api.openUpdate()),
          toggle(t("Check for updates", "ตรวจหาเวอร์ชันใหม่"), "checkUpdates",
            t("Checks GitHub once a day. You decide when to install.", "ตรวจจาก GitHub วันละครั้ง คุณเลือกติดตั้งเองได้"), into)),
      );
    },
  };

  const summary = (page: Pane) => ({
    models: t("For tasks you start in Vayun. Your MCP client still uses its own planner.", "สำหรับงานที่เริ่มใน Vayun งานจาก MCP ยังใช้โมเดลหลักของไคลเอนต์วางแผน"),
    decision: t("Choose a helper for MCP plans. Test a key before saving.", "เลือกตัวช่วยสำหรับงานผ่าน MCP และทดสอบคีย์ก่อนบันทึกได้"),
    mcp: t("Connect your AI tools and choose where Vayun asks for approval.", "ให้ AI ที่คุณใช้ควบคุมแอปผ่าน Vayun และเลือกว่าจะยืนยันคำสั่งที่ไหน"),
    appearance: t("Choose how Vayun opens, looks and listens.", "ปรับหน้าตาแถบควบคุม ภาษา และการเริ่มแอป"),
    privacy: t("Approval and pause changes apply now. Answer pending questions or resume paused tasks yourself.",
      "การยืนยันและการพักงานมีผลทันที คำถามที่ค้างอยู่ยังต้องตอบ และงานที่พักไว้ต้องกดทำต่อ"),
    shortcuts: t("Select a shortcut and press new keys. Press Esc to cancel.", "เลือกคำสั่งแล้วกดปุ่มใหม่ กด Esc เพื่อยกเลิก"),
    notes: t("Give Vayun instructions for a specific app.", "ระบุวิธีทำงานที่ต้องการสำหรับแต่ละแอป"),
    history: t("Review requests and results saved on this device.", "ดูคำสั่งและผลลัพธ์ที่บันทึกในเครื่องนี้"),
    updates: t("Check your current version and manage update checks.", "ดูเวอร์ชันที่ใช้อยู่และตั้งค่าการตรวจอัปเดต"),
  })[page];

  let revision = 0;
  const show = async (next: string): Promise<void> => {
    const page = resolve(next);
    const id = ++revision;
    const changed = page !== pane;
    pane = page;
    syncModels = () => {};
    refreshModes = async () => {};
    nav.select(page);
    const menu = el("select", { name: "settings-language", "aria-label": t("Settings language", "ภาษาหน้าตั้งค่า") }, [
      el("option", { value: "th" }, ["ไทย"]), el("option", { value: "en" }, ["English"]),
    ]);
    menu.value = language;
    menu.addEventListener("change", async () => {
      language = menu.value === "th" ? "th" : "en";
      rememberLanguage(language);
      t = language === "th" ? thai : english;
      shell.lang = language;
      nav = settingsNavigation(t, (page) => void show(page));
      shell.replaceChildren(nav.sidebar, body);
      await show(page);
      body.querySelector<HTMLSelectElement>("[name=settings-language]")?.focus();
    });
    const title = el("h1", { id: "settings-title" }, [pageName(page, t)]);
    const header = el("header", { class: "settings-header" }, [
      title, el("div", { class: "settings-language" }, [settingsIcon("language"), menu]),
      el("p", {}, [summary(page)]),
    ]);
    const content = el("div", { class: "pane-body", "data-pane": page, "aria-busy": "true" });
    body.replaceChildren(header, content);
    if (changed) document.documentElement.scrollTop = 0;
    try {
      await panes[page](content);
    } catch (error) {
      content.append(alert(messageOf(error)));
    } finally {
      if (id === revision) content.removeAttribute("aria-busy");
    }
  };

  await show(pane);
  const update = (next: Settings): void => {
    settings = next;
    if (pane === "models") {
      syncModels();
      void refreshModes();
    }
  };

  return { show, update };
}
