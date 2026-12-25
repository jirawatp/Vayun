// The provider, model and key fields that the welcome window and Settings both show.
import type { ModelRef } from "../core/modelRef";
import { PROVIDER_LIST, type ProviderInfo } from "../core/providers";
import { el } from "../ui/dom";
import type { KeyStatus, Settings } from "./api";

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

function keyNote(provider: ProviderInfo, status: KeyStatus): string {
  if (status.found) return `${status.variable} is set. To replace it, paste a new key. A variable set in your shell wins.`;
  const source = provider.keyPage === null ? "" : `Get one at ${provider.keyPage}. `;
  return `${source}Stored in the system keychain as ${status.variable}. A variable set in your shell wins.`;
}

/** The key note beside a chooser, which can look for the keys again. */
function sourceNote(provider: ProviderInfo, status: KeyStatus): string {
  if (status.source === "environment") {
    return `${status.variable} is set on this computer and wins over a saved key. To use another key, change it there, then choose Check again.`;
  }
  if (status.source === "keychain") return "Saved in the system keychain. To replace it, paste a new key.";
  return `${provider.keyPage === null ? "" : `Get one at ${provider.keyPage}. `}It will be saved in the system keychain.`;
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

/** The listed provider with this id, or the first one, as for Demo, which is not listed. */
function providerFor(id: string): ProviderInfo {
  const found = PROVIDER_LIST.find((listed) => listed.id === id);
  return found === undefined ? (PROVIDER_LIST[0] as ProviderInfo) : found;
}

class ModelPicker {
  private readonly select = el("select", {}, PROVIDER_LIST.map((listed) => el("option", { value: listed.id }, [listed.name])));
  private readonly address = el("input", { type: "text", spellcheck: "false", autocomplete: "off" });
  private readonly addressRow = modelField("Address", this.address);
  private readonly model = el("input", { type: "text", spellcheck: "false", autocomplete: "off" });
  private readonly key = el("input", { type: "password", spellcheck: "false", autocomplete: "off" });
  private readonly note = el("span", { class: "hint" });
  private readonly keyRow = modelField("API key", this.key, this.note);
  private readonly about = el("p", { class: "hint" });
  private readonly error = el("p", { class: "alert", role: "alert" });
  private readonly saveButton: HTMLButtonElement;
  private readonly fields: HTMLFieldSetElement;
  readonly form: HTMLFormElement;
  private inUse: ModelChoice;
  private provider: ProviderInfo;
  /** The picked provider's key status, or null when it could not be checked. */
  private checking: Promise<KeyStatus | null> = Promise.resolve(null);

  constructor(private readonly api: ModelPickerApi, private readonly options: ModelPickerOptions) {
    this.saveButton = el("button", { type: "submit", class: "btn primary" }, [options.saveLabel]);
    this.fields = el("fieldset", {}, [
      options.chooser === undefined ? modelField("Provider", this.select) : options.chooser.node,
      this.addressRow,
      modelField("Model", this.model),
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
    this.model.placeholder = picked.exampleModel;
    this.key.value = "";
    this.addressRow.hidden = picked.address !== null;
    this.keyRow.hidden = picked.keyVariable === null;
    this.about.textContent = picked.about;
    this.error.textContent = "";
    this.check();
  }

  /** Checks the picked provider's key. A late answer for a provider picked earlier is not shown. */
  private check(): void {
    const asked = this.provider;
    this.note.textContent = "";
    this.key.disabled = false;
    this.key.placeholder = asked.keyOptional ? "Only if your server needs one" : `Paste your ${asked.name} key`;
    this.checking = this.api.keyStatus(asked.id).catch(() => null);
    void this.checking.then((status) => {
      if (this.provider === asked) this.showKey(status);
    });
  }

  private showKey(status: KeyStatus | null): void {
    this.address.placeholder = status?.addressFound === true ? "VAYUN_API_BASE is set" : "https://your-server/v1";
    this.note.classList.toggle("ok", status !== null && status.found);
    const noteOf = this.options.chooser === undefined ? keyNote : sourceNote;
    this.note.textContent = status === null ? "Could not check the API key." : noteOf(this.provider, status);
    if (this.options.chooser === undefined || status?.source !== "environment") return;
    // A key pasted here would be saved and never used.
    this.key.value = "";
    this.key.disabled = true;
    this.key.placeholder = `Using ${status.variable}`;
  }

  private async submit(): Promise<void> {
    this.fields.disabled = true;
    this.error.textContent = "";
    try {
      this.inUse = await this.save();
    } catch (failure) {
      this.fields.disabled = false;
      this.error.textContent = failure instanceof Error ? failure.message : String(failure);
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
    if (model.model === "") throw new Refused("Enter a model ID.", this.model);
    await this.saveKey(status);
    await this.api.saveModel({ model, ...address });
    return { ...this.inUse, model, ...address };
  }

  private async checkedStatus(): Promise<KeyStatus> {
    const status = await this.checking;
    if (status !== null) return status;
    this.check();
    throw new Refused("Could not check the API key. Try again.", this.saveButton);
  }

  private enteredAddress(status: KeyStatus): string | null {
    const entered = this.address.value.trim();
    if (entered === "" && status.addressFound) return null;
    if (entered === "") throw new Refused("Enter the server address.", this.address);
    if (isServerAddress(entered)) return entered;
    throw new Refused("Enter an address that starts with http:// or https://, with no key in it.", this.address);
  }

  private async saveKey(status: KeyStatus): Promise<void> {
    const pasted = this.key.value.trim();
    if (pasted === "") {
      if (status.found || this.provider.keyOptional) return;
      throw new Refused(`Paste your ${this.provider.name} key.`, this.key);
    }
    if (status.variable !== null) await this.storeKey(status.variable, pasted);
  }

  private async storeKey(variable: string, pasted: string): Promise<void> {
    try {
      await this.api.storeKey(variable, pasted);
    } catch {
      throw new Refused(`Could not confirm that ${variable} was saved. Check your system keychain and try again.`, this.key);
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
