// The provider, model and key fields that the welcome window and Settings both show.
import type { ModelRef } from "../core/modelRef";
import { PROVIDER_LIST, type ProviderInfo } from "../core/providers";
import { el } from "../ui/dom";
import type { KeyStatus, Settings } from "./api";
import { english, type SettingsCopy } from "./settingsCopy";

/** The fields of Settings that the picker shows. */
export type ModelChoice = Pick<Settings, "model" | "customAddress">;
/** What it saves: the address only when a custom server is chosen, so another window's address is never put back. */
export type ModelChange = Pick<Settings, "model"> & Partial<ModelChoice>;

export interface ModelPickerApi {
  keyStatus(provider: string): Promise<KeyStatus>;
  /** Keeps the key in the system keychain. It is never written to a file. */
  storeKey(variable: string, key: string): Promise<void>;
  /** Rejects with a message a person can read. */
  saveModel(change: ModelChange): Promise<void>;
}

/** What the provider is picked with, where it is not the plain list. It also says where each key was found. */
export interface ProviderChooser {
  node: HTMLElement;
  set(id: string): void;
  onPick(picked: (id: string) => void): void;
  /** Called after the keys were looked for again. */
  onRecheck(rechecked: () => void): void;
}

export interface ModelPickerOptions {
  /** Omitted by the welcome window, which has its own key discovery instructions. */
  t?: SettingsCopy;
  chooser?: ProviderChooser;
  inUse: ModelChoice;
  saveLabel: string;
  /** Buttons shown beside Save. */
  actions: HTMLElement[];
  saved: (choice: ModelChoice) => void;
}

/** Why a save stopped, and the field to fix it in. */
class Refused extends Error {
  constructor(message: string, readonly field: HTMLElement) {
    super(message);
  }
}

export function modelField(label: string, control: HTMLElement, note: HTMLElement | null = null): HTMLLabelElement {
  return el("label", { class: "field-row" }, [el("span", { class: "label" }, [label]), control, ...(note === null ? [] : [note])]);
}

function keyNote(provider: ProviderInfo, status: KeyStatus, t?: SettingsCopy): string {
  if (t) {
    if (status.source === "environment") return t(
      `${status.variable} is set in your environment. It takes priority over any key saved here.`,
      `Vayun ใช้คีย์จากตัวแปรระบบ ${status.variable} ก่อนคีย์ที่บันทึกไว้ที่นี่`,
    );
    if (status.found) return t(
      `${status.variable} is set. Leave this blank to keep it or paste a new key to replace it.`,
      `มีคีย์ ${status.variable} แล้ว เว้นว่างเพื่อใช้คีย์เดิม หรือวางคีย์ใหม่เพื่อเปลี่ยน`,
    );
    const page = provider.keyPage;
    const source = page === null ? "" : t(`Get a key at ${page}. `, `สร้างคีย์ที่ ${page} `);
    return source + t("Vayun saves it in the system keychain.", "Vayun จะเก็บคีย์ไว้ในที่เก็บคีย์ของเครื่อง");
  }
  if (status.found) return `${status.variable} is set. To replace it, paste a new key. A variable set in your shell wins.`;
  const source = provider.keyPage === null ? "" : `Get one at ${provider.keyPage}. `;
  return `${source}Stored in the system keychain as ${status.variable}. A variable set in your shell wins.`;
}

function providerHint(provider: ProviderInfo, t: SettingsCopy): string {
  switch (provider.id) {
    case "ollama":
      return t(provider.about, "เปิด Ollama แล้วโหลดโมเดลก่อนใช้งาน ไม่ต้องใช้คีย์");
    case "lmstudio":
      return t(provider.about, "เปิดเซิร์ฟเวอร์ LM Studio แล้วโหลดโมเดลก่อนใช้งาน ไม่ต้องใช้คีย์");
    case "custom":
      return t(
        "Use an OpenAI-compatible server. Vayun sends your key to this address. Use HTTPS for remote servers.",
        "ใช้เซิร์ฟเวอร์ที่รองรับ API แบบ OpenAI โดย Vayun จะส่งคีย์ไปยังที่อยู่นี้ ถ้าอยู่คนละเครื่องให้ใช้ HTTPS",
      );
    default:
      return provider.about;
  }
}

/** The key note beside a chooser, which can look for the keys again. */
function sourceNote(provider: ProviderInfo, status: KeyStatus, t: SettingsCopy): string {
  if (status.source === "environment") {
    return t(
      `${status.variable} is set on this computer and wins over a saved key. To use another key, change it there, then choose Check again.`,
      `Vayun ใช้คีย์จากตัวแปรระบบ ${status.variable} ก่อนคีย์ที่บันทึกไว้ หากต้องการเปลี่ยน ให้แก้ตัวแปรนี้แล้วตรวจสอบอีกครั้ง`,
    );
  }
  if (status.source === "keychain") return t(
    "Saved in the system keychain. To replace it, paste a new key.",
    "บันทึกในที่เก็บคีย์ของเครื่องแล้ว วางคีย์ใหม่เพื่อเปลี่ยน",
  );
  const page = provider.keyPage;
  const source = page === null ? "" : t(`Get one at ${page}. `, `สร้างคีย์ที่ ${page} `);
  return source + t("It will be saved in the system keychain.", "ระบบจะบันทึกไว้ในที่เก็บคีย์ของเครื่อง");
}

/** Whether a task can start with this choice: it has its key, or its address when it is a server of the person's own. */
export function isReady(choice: ModelChoice, status: KeyStatus): boolean {
  if (providerFor(choice.model.provider).address !== null) return status.found;
  return choice.customAddress !== null || status.addressFound;
}

/** A base address without a key in it: the settings file keeps it as plain text. */
function isServerAddress(text: string): boolean {
  if (!/^https?:\/\/[^?#]+$/i.test(text) || !URL.canParse(text)) return false;
  const url = new URL(text);
  return url.username + url.password === "";
}

/** Plain http to another computer: the same rule as `task_server` in src-tauri/src/decision.rs. */
function isOpenAddress(text: string): boolean {
  if (!/^http:\/\//i.test(text) || !URL.canParse(text)) return false;
  return !["localhost", "127.0.0.1", "[::1]"].includes(new URL(text).hostname);
}

/** The listed provider with this id, or the first one, as for Demo, which is not listed. */
function providerFor(id: string): ProviderInfo {
  const found = PROVIDER_LIST.find((listed) => listed.id === id);
  return found === undefined ? (PROVIDER_LIST[0] as ProviderInfo) : found;
}

class ModelPicker {
  private readonly t: SettingsCopy;
  private readonly select = el("select", {}, PROVIDER_LIST.map((listed) => el("option", { value: listed.id }, [listed.name])));
  private readonly address = el("input", { type: "text", spellcheck: "false", autocomplete: "off" });
  private readonly addressRow: HTMLLabelElement;
  /** Says what an address without encryption exposes. */
  private readonly exposed = el("p", { class: "warn", role: "status" });
  private readonly model = el("input", { type: "text", spellcheck: "false", autocomplete: "off" });
  private readonly key = el("input", { type: "password", spellcheck: "false", autocomplete: "off" });
  private readonly note = el("span", { class: "hint" });
  private readonly keyRow: HTMLLabelElement;
  private readonly about = el("p", { class: "hint" });
  private readonly error = el("p", { class: "alert", role: "alert" });
  private readonly saveButton: HTMLButtonElement;
  private readonly fields: HTMLFieldSetElement;
  readonly form: HTMLFormElement;
  private inUse: ModelChoice;
  private provider: ProviderInfo;
  /** The picked provider's key status, or null when it could not be checked. */
  private checking: Promise<KeyStatus | null> = Promise.resolve(null);
  /** The address in the shell, used while none is entered, is plain http on another computer. */
  private shellOpen = false;

  constructor(private readonly api: ModelPickerApi, private readonly options: ModelPickerOptions) {
    const t = options.t ?? english;
    this.t = t;
    this.addressRow = modelField(t("Address", "ที่อยู่เซิร์ฟเวอร์"), this.address);
    this.keyRow = modelField(t("API key", "คีย์ API"), this.key, this.note);
    this.saveButton = el("button", { type: "submit", class: "btn primary" }, [options.saveLabel]);
    this.fields = el("fieldset", {}, [
      options.chooser === undefined ? modelField(t("Provider", "ผู้ให้บริการ"), this.select) : options.chooser.node,
      this.addressRow,
      this.exposed,
      modelField(t("Model", "รหัสโมเดล"), this.model),
      this.keyRow,
      this.about,
      this.error,
      el("div", { class: "actions" }, [this.saveButton, ...options.actions]),
    ]);
    this.form = el("form", { class: "model-picker" }, [this.fields]);
    this.inUse = options.inUse;
    this.provider = providerFor(options.inUse.model.provider);
    if (options.inUse.customAddress !== null) this.address.value = options.inUse.customAddress;
    this.show();
    const pick = (id: string): void => {
      this.provider = providerFor(id);
      this.show();
    };
    this.select.addEventListener("change", () => pick(this.select.value));
    options.chooser?.onPick(pick);
    // While typing, so that the Save button does not move away from under a click.
    this.address.addEventListener("input", () => this.showExposed());
    options.chooser?.onRecheck(() => this.check());
    this.form.addEventListener("submit", (event) => {
      event.preventDefault();
      if (!this.fields.disabled) void this.submit();
    });
  }

  private show(): void {
    const picked = this.provider;
    this.select.value = picked.id;
    this.options.chooser?.set(picked.id);
    this.model.value = this.inUse.model.provider === picked.id ? this.inUse.model.model : picked.suggestedModel;
    this.model.placeholder = this.options.t && picked.exampleModel === "YOUR_MODEL_ID"
      ? this.t("Enter the provider’s model ID", "กรอกรหัสโมเดลจากผู้ให้บริการ")
      : picked.exampleModel;
    this.key.value = "";
    this.addressRow.hidden = picked.address !== null;
    this.keyRow.hidden = picked.keyVariable === null;
    this.about.textContent = this.options.t ? providerHint(picked, this.t) : picked.about;
    this.error.textContent = "";
    this.check();
  }

  /** Checks the picked provider's key. A late answer for a provider picked earlier is not shown. */
  private check(): void {
    const asked = this.provider;
    this.shellOpen = false;
    this.showExposed();
    this.note.textContent = "";
    this.key.disabled = false;
    this.key.placeholder = asked.keyOptional
      ? this.t("Only if your server needs one", "กรอกเฉพาะเมื่อเซิร์ฟเวอร์ต้องใช้คีย์")
      : this.t(`Paste your ${asked.name} key`, `วางคีย์ ${asked.name}`);
    this.checking = this.api.keyStatus(asked.id).catch(() => null);
    void this.checking.then((status) => {
      if (this.provider === asked) this.showKey(status);
    });
  }

  private showExposed(): void {
    const entered = this.address.value.trim();
    const open = this.provider.address === null && (entered === "" ? this.shellOpen : isOpenAddress(entered));
    this.exposed.hidden = !open;
    this.exposed.textContent = !open ? "" : this.t(
      "This address is not encrypted. Your key, your requests and pictures of your windows cross the network unencrypted, and others on it can read and change them. Use https:// if the server offers it.",
      "ที่อยู่นี้ไม่เข้ารหัส คีย์ คำขอ และภาพหน้าต่างของคุณจะส่งผ่านเครือข่ายโดยไม่เข้ารหัส คนอื่นในเครือข่ายอ่านและแก้ไขได้ ถ้าเซิร์ฟเวอร์รองรับ ให้ใช้ https://",
    );
  }

  private showKey(status: KeyStatus | null): void {
    this.shellOpen = status?.addressOpen === true;
    this.showExposed();
    this.address.placeholder = status?.addressFound === true
      ? this.t("VAYUN_API_BASE is set", "ใช้ที่อยู่จาก VAYUN_API_BASE")
      : "https://your-server/v1";
    this.note.classList.toggle("ok", status !== null && status.found);
    this.note.textContent = status === null
      ? this.t("Could not check the API key.", "ตรวจสอบคีย์ API ไม่ได้")
      : this.options.chooser === undefined
        ? keyNote(this.provider, status, this.options.t)
        : sourceNote(this.provider, status, this.t);
    if (this.options.chooser === undefined || status?.source !== "environment") return;
    // A key pasted here would be saved and never used.
    this.key.value = "";
    this.key.disabled = true;
    this.key.placeholder = this.t(`Using ${status.variable}`, `ใช้คีย์จาก ${status.variable}`);
  }

  private async submit(): Promise<void> {
    this.fields.disabled = true;
    this.error.textContent = "";
    try {
      this.inUse = await this.save();
    } catch (failure) {
      this.fields.disabled = false;
      this.error.textContent = failure instanceof Refused ? failure.message : this.t(
        failure instanceof Error ? failure.message : String(failure),
        "บันทึกโมเดลไม่ได้ ตรวจสอบการตั้งค่าแล้วลองอีกครั้ง",
      );
      (failure instanceof Refused ? failure.field : this.saveButton).focus();
      return;
    }
    this.fields.disabled = false;
    this.saveButton.focus();
    this.options.saved(this.inUse);
  }

  /** The key goes first: when it cannot be stored, the model in use stays. */
  private async save(): Promise<ModelChoice> {
    const status = await this.checkedStatus();
    const address = this.provider.address === null ? { customAddress: this.enteredAddress(status) } : {};
    const model = { provider: this.provider.id, model: this.model.value.trim() };
    if (model.model === "") throw new Refused(this.t("Enter a model ID.", "กรอกรหัสโมเดล"), this.model);
    await this.saveKey(status);
    await this.api.saveModel({ model, ...address });
    return { ...this.inUse, model, ...address };
  }

  private async checkedStatus(): Promise<KeyStatus> {
    const status = await this.checking;
    if (status !== null) return status;
    this.check();
    throw new Refused(this.t("Could not check the API key. Try again.", "ตรวจสอบคีย์ API ไม่ได้ ลองอีกครั้ง"), this.saveButton);
  }

  private enteredAddress(status: KeyStatus): string | null {
    const entered = this.address.value.trim();
    if (entered === "" && status.addressFound) return null;
    if (entered === "") throw new Refused(this.t("Enter the server address.", "กรอกที่อยู่เซิร์ฟเวอร์"), this.address);
    if (isServerAddress(entered)) return entered;
    throw new Refused(this.t(
      "Enter an address that starts with http:// or https://, with no key in it.",
      "กรอกที่อยู่ที่ขึ้นต้นด้วย http:// หรือ https:// โดยไม่ใส่คีย์ในที่อยู่",
    ), this.address);
  }

  private async saveKey(status: KeyStatus): Promise<void> {
    const pasted = this.key.value.trim();
    if (pasted === "") {
      if (status.found || this.provider.keyOptional) return;
      throw new Refused(this.t(`Paste your ${this.provider.name} key.`, `วางคีย์ ${this.provider.name}`), this.key);
    }
    if (status.variable !== null) await this.storeKey(status.variable, pasted);
  }

  private async storeKey(variable: string, pasted: string): Promise<void> {
    try {
      await this.api.storeKey(variable, pasted);
    } catch {
      throw new Refused(this.t(
        `Could not confirm that ${variable} was saved. Check your system keychain and try again.`,
        `ยืนยันไม่ได้ว่าบันทึก ${variable} แล้ว ตรวจสอบที่เก็บคีย์ของเครื่องแล้วลองอีกครั้ง`,
      ), this.key);
    }
    this.key.value = "";
    this.check();
  }
}

/** Locks the form while one of its other buttons saves, so two saves never overlap. */
export async function whileLocked<T>(action: HTMLButtonElement, save: () => Promise<T>): Promise<T> {
  const fields = action.closest("fieldset") as HTMLFieldSetElement;
  fields.disabled = true;
  try {
    return await save();
  } finally {
    fields.disabled = false;
  }
}

export function createModelPicker(api: ModelPickerApi, options: ModelPickerOptions): HTMLFormElement {
  return new ModelPicker(api, options).form;
}
