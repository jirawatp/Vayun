import type { VoiceProvider } from "../core/protocol";
import { PROVIDER_LIST } from "../core/providers";
import { el, setText } from "./dom";
import { onlyTalks, reachOf, type VoiceReach } from "./voiceReach";

/** Mirrors `VoiceSource` in src-tauri/src/settings.rs. */
export type VoiceSource = "dictation" | "gemini" | "openai" | "openrouter" | "qwen";

/** Mirrors `VoiceKey` in src-tauri/src/voice_setup.rs: variable names only, never a value. */
export interface VoiceKey {
  /** `found` is on this computer, and the person has not said voice may use it. */
  state: "ready" | "found" | "missing";
  variables: string[];
  demo: boolean;
  /** Present only when this build supports audio without pictures or spoken approvals (`voiceReach.ts`). */
  audioOnlyBlocked?: boolean;
  /** Sent by a Windows build that can begin a task before the sentence ends. */
  earlyStart?: boolean;
}

/** Mirrors `Models` in src-tauri/src/voice_setup.rs. */
export interface VoiceModels {
  missingBytes: number;
  /** What a download cannot fix. */
  problem: string | null;
}

/** What setting up cloud voice needs from the core. Every call rejects with a message a person can read. */
export interface VoiceSetupApi {
  /** Set on Windows, where the voice of one build only talks: the boxes wait for its answer (`voiceReach.ts`). */
  windows?: boolean;
  /** The selected voice, or dictation if none was selected. */
  chosen(): Promise<VoiceSource>;
  key(source: VoiceSource): Promise<VoiceKey>;
  /** Keeps the voice, and with it the consent to use its key. It turns nothing on now. */
  choose(source: VoiceSource): Promise<void>;
  /** Keeps the key in the system keychain. It is never written to a file. */
  storeKey(variable: string, key: string): Promise<void>;
  /** Check the voice being previewed, which may differ from the saved voice. */
  models(source: VoiceSource): Promise<VoiceModels>;
  /** Fetches the missing models, and ends once they are there. */
  download(source: VoiceSource): Promise<void>;
  /** Hears how far a download is, whichever window started it, and `null` when it ends. */
  watchDownload(heard: (at: { done: number; total: number } | null) => void): void;
}

export interface CloudSource {
  id: VoiceProvider;
  label: string;
  note: string;
  /** Who receives the speech. */
  maker: string;
  keyName: string;
  billing: string;
}

/** In the order the list shows them. */
export const CLOUD_SOURCES: Record<VoiceProvider, CloudSource> = {
  gemini: { id: "gemini", label: "Gemini", note: "", maker: "Gemini", keyName: "Gemini", billing: "Left on, it listens whenever you open the bar. Billed to your Gemini key. Speak over a reply to interrupt." },
  openai: { id: "openai", label: "GPT Realtime", note: "", maker: "OpenAI", keyName: "OpenAI", billing: "Left on, it listens whenever you open the bar. Billed to your OpenAI key. Speak over a reply to interrupt." },
  openrouter: { id: "openrouter", label: "OpenRouter", note: "GPT Realtime", maker: "OpenRouter and OpenAI", keyName: "OpenRouter", billing: "Left on, it listens whenever you open the bar. Each sentence goes to OpenRouter and OpenAI for conversation and again for transcription. Both are billed to your OpenRouter key." },
  qwen: { id: "qwen", label: "Qwen", note: "", maker: "Qwen", keyName: "DashScope", billing: "Left on, it listens whenever you open the bar. Billed to your DashScope key. Speak over a reply to interrupt." },
  "gpt-live": { id: "gpt-live", label: "GPT-Live-1.2", note: "Preview", maker: "OpenAI", keyName: "OpenAI", billing: "Billed by time, up to 60 seconds per session. $0.05/min for audio or $0.07/min with video." },
};

/** The source to keep for a cloud provider; the GPT-Live preview is started from the command line and never kept. */
export const keptSource = ({ id }: CloudSource): VoiceSource | null => (id === "gpt-live" ? null : id);

export const reasonOf = (error: unknown): string => (error instanceof Error ? error.message : String(error));

function action(label: string, onClick: () => void): HTMLButtonElement {
  const node = el("button", { type: "button", class: "btn" }, [label]);
  node.addEventListener("click", onClick);
  return node;
}

/** What one part of the setup is: checked, or why it could not be. */
type Checked<T> = { is: T } | { failed: string } | null;
const known = <T>(checked: Checked<T>): T | null => (checked !== null && "is" in checked ? checked.is : null);

/** What cloud voice still needs for one provider, with the button that gets each thing. */
export class VoiceChecklist {
  private readonly title = el("strong");
  private readonly keyItem = el("div", { class: "voice-item", "data-part": "voice-key" });
  private readonly modelsItem = el("div", { class: "voice-item", "data-part": "voice-models" });
  readonly node = el("div", { class: "voice-checklist", "data-part": "voice-checklist", role: "status" }, [
    this.title, this.keyItem, this.modelsItem,
  ]);
  private source: CloudSource | null = null;
  private key: Checked<VoiceKey> = null;
  private models: Checked<VoiceModels> = null;
  private audioConflict: boolean | null = null;
  private keyCheck = 0;
  private modelCheck = 0;
  /** How much of the download is done, from 0 to 100, or null when none goes on. */
  private percent: number | null = null;
  /** Why the download started here failed. */
  private downloadError = "";

  constructor(
    private readonly api: VoiceSetupApi,
    private readonly changed: () => void,
    private readonly chose: (source: VoiceSource) => void,
  ) {
    api.watchDownload((at) => {
      if (at !== null) return this.drawDownload(Math.floor((at.done * 100) / at.total));
      this.percent = null;
      void this.checkModels();
    });
  }

  /** Checks again for this provider; `null`, or the preview, needs nothing from here. */
  show(source: CloudSource | null): void {
    this.source = source !== null && keptSource(source) !== null ? source : null;
    this.key = null;
    this.models = null;
    this.audioConflict = null;
    this.keyCheck++;
    this.modelCheck++;
    if (this.percent === null) this.modelsItem.replaceChildren();
    this.downloadError = "";
    this.drawKey("");
    if (this.source === null) return;
    void this.checkKey();
    if (this.percent === null) void this.checkModels();
  }

  /** Keep the selected provider's controls live without polling the keychain. */
  updateAudioOptions(conflict: boolean): void {
    // Do not clear a saved restriction on an initial draw with default controls.
    if ((this.audioConflict ?? false) === conflict) return;
    this.audioConflict = conflict;
    if (known(this.key)?.audioOnlyBlocked !== undefined) this.drawTitle(false);
  }

  /** What the voice shown can do, as far as the app has said. */
  get reach(): VoiceReach {
    return reachOf(known(this.key), this.api.windows === true);
  }

  /** The app said that the voice shown only talks. */
  get onlyTalks(): boolean {
    return onlyTalks(known(this.key));
  }

  private get blocked(): boolean {
    const saved = known(this.key)?.audioOnlyBlocked;
    return saved !== undefined && (this.audioConflict ?? saved);
  }

  /** `false` once one thing is known to be missing, `null` while a check is out or failed. */
  get ready(): boolean | null {
    const gaps = this.source === null ? [] : this.gaps();
    return gaps.includes(true) ? false : gaps.includes(null) ? null : true;
  }

  /** Whether the key, and whether the models, are still to be set up; `null` where that is not known. */
  private gaps(): (boolean | null)[] {
    const [key, models] = [known(this.key), known(this.models)];
    return [key && (key.state !== "ready" || key.demo), models && (models.missingBytes !== 0 || models.problem !== null), this.blocked];
  }

  private async checkKey(): Promise<void> {
    const asked = this.source;
    if (asked === null) return;
    const check = ++this.keyCheck;
    const key = await this.api.key(asked.id as VoiceSource).then((is) => ({ is }), (error: unknown) => ({ failed: reasonOf(error) }));
    if (this.keyCheck !== check) return;
    this.key = key;
    this.drawKey("");
  }

  private async checkModels(): Promise<void> {
    const source = this.source && keptSource(this.source);
    if (source === null) return;
    const check = ++this.modelCheck;
    const models = await this.api.models(source).then((is) => ({ is }), (failure: unknown) => ({ failed: reasonOf(failure) }));
    if (this.modelCheck !== check) return;
    this.models = models;
    if (known(this.models)?.missingBytes === 0) this.downloadError = "";
    this.drawModels();
  }

  private drawTitle(notify = true): void {
    const left = this.gaps().filter((gap) => gap === true).length;
    setText(this.title, this.blocked ? "This voice supports audio only. Clear both screen options and turn off “Approve confirmations by voice” in Settings."
      : this.key === null || this.models === null ? "Checking what cloud voice needs"
      : left > 0 ? `Cloud voice is off. ${left} ${left === 1 ? "thing" : "things"} left to set up`
      : this.ready === null ? "Couldn't check all that cloud voice needs" : "Cloud voice is ready");
    if (notify) this.changed();
  }

  private drawKey(error: string): void {
    this.keyItem.replaceChildren(...this.keyParts(), ...alert(error));
    this.drawTitle();
  }

  private keyParts(): (HTMLElement | string)[] {
    if (this.source === null || this.key === null) return [];
    if ("failed" in this.key) return [this.key.failed];
    const { state, variables, demo } = this.key.is;
    const { id, keyName } = this.source;
    if (demo) return ["Cloud voice does not work with the Demo model. Pick another in Settings → Models."];
    if (state === "ready") return [`${keyName} key added`];
    if (state === "found") {
      return [`Found ${variables.join(", ")} on this computer. Your ${keyName} account is billed for its use.`,
        action("Use this key", () => void this.change(() => this.choose(id as VoiceSource)))];
    }
    const provider = PROVIDER_LIST.find(({ keyVariable }) => keyVariable === variables[0]);
    if (provider === undefined) {
      const help = id === "qwen" && variables.includes("DASHSCOPE_REGION")
        ? " Use cn-beijing or ap-southeast-1 to match your Model Studio workspace." : "";
      return [`Set ${variables.join(", ")} in your shell, then start Vayun again.${help}`];
    }
    return this.keyField(id as VoiceSource, provider.keyVariable as string, keyName, provider.keyPage);
  }

  private keyField(source: VoiceSource, variable: string, keyName: string, page: string | null): (HTMLElement | string)[] {
    const input = el("input", { type: "password", spellcheck: "false", autocomplete: "off", "aria-label": `${keyName} key`, placeholder: `Paste your ${keyName} key` });
    const save = (): void => {
      const key = input.value.trim();
      if (key === "") return input.focus();
      void this.change(async () => {
        await this.api.storeKey(variable, key);
        await this.choose(source);
      });
    };
    input.addEventListener("keydown", (event) => {
      if (event.key === "Enter") save();
    });
    return [`Needs your ${keyName} key.${page === null ? "" : ` Get one at ${page}.`} It is kept in the system keychain.`, input, action("Save key", save)];
  }

  private async choose(source: VoiceSource): Promise<void> {
    await this.api.choose(source);
    this.chose(source);
  }

  /** Makes one change to the key, its buttons off meanwhile, and shows what is true after. */
  private async change(make: () => Promise<void>): Promise<void> {
    const asked = this.source;
    for (const node of this.keyItem.querySelectorAll<HTMLButtonElement | HTMLInputElement>("button, input")) node.disabled = true;
    try {
      await make();
    } catch (error) {
      if (this.source === asked) this.drawKey(reasonOf(error));
      return;
    }
    if (this.source === asked) await this.checkKey();
  }

  private drawModels(): void {
    this.modelsItem.replaceChildren(...this.modelsParts(), ...alert(this.downloadError));
    this.drawTitle();
  }

  private modelsParts(): (HTMLElement | string)[] {
    if (this.percent !== null) return [`Downloading the speech models: ${this.percent}%`];
    if (this.models === null) return [];
    if ("failed" in this.models) return [this.models.failed];
    const { missingBytes, problem } = this.models.is;
    if (problem !== null) return [problem];
    if (missingBytes === 0) return ["Speech models are on this computer"];
    const source = this.source && keptSource(this.source);
    if (source === null) return [];
    const detail = source !== "dictation" && missingBytes < 1e6
      ? `Needs a local speech detector, ${Math.ceil(missingBytes / 1000)} KB from GitHub. It detects when you speak.`
      : `Needs local speech models, ${Math.round(missingBytes / 1e6)} MB from GitHub. They hear “stop” without the cloud.`;
    return [detail, action("Download", () => void this.download(source))];
  }

  private async download(source: VoiceSource): Promise<void> {
    if (this.source?.id !== source || this.percent !== null) return;
    this.drawDownload(0);
    try {
      await this.api.download(source);
    } catch (error) {
      this.percent = null;
      if (this.source?.id !== source) {
        void this.checkModels();
        return;
      }
      this.downloadError = reasonOf(error);
      this.drawModels();
    }
  }

  private drawDownload(percent: number): void {
    this.percent = percent;
    this.downloadError = "";
    this.drawModels();
  }
}

const alert = (error: string): HTMLElement[] => (error === "" ? [] : [el("p", { class: "voice-error", role: "alert" }, [error])]);
