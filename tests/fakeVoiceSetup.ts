import type { VoiceKey, VoiceModels, VoiceSetupApi, VoiceSource } from "../src/ui/voiceChecklist";

/** A computer with a Gemini key in its shell, no Qwen workspace and no speech models. */
export class FakeVoiceSetup implements VoiceSetupApi {
  windows?: boolean;
  source: VoiceSource = "dictation";
  keys: Record<string, VoiceKey> = {
    gemini: { state: "found", variables: ["GEMINI_API_KEY"], demo: false },
    openai: { state: "found", variables: ["OPENAI_API_KEY"], demo: false },
    openrouter: { state: "ready", variables: ["OPENROUTER_API_KEY"], demo: false },
    qwen: { state: "missing", variables: ["DASHSCOPE_REGION", "DASHSCOPE_WORKSPACE_ID"], demo: false },
  };
  missing: VoiceModels = { missingBytes: 135_013_862, problem: null };
  stored: [string, string][] = [];
  asked: string[] = [];
  checkedModels: VoiceSource[] = [];
  downloadedFor: VoiceSource[] = [];
  downloads = 0;
  broken = false;
  refuse: string | null = null;
  private readonly watchers: ((at: { done: number; total: number } | null) => void)[] = [];
  private ended: { ok: () => void; bad: (error: Error) => void } | null = null;
  private held: Promise<void> | null = null;

  chosen = async (): Promise<VoiceSource> => this.source;
  key = async (source: VoiceSource): Promise<VoiceKey> => {
    this.asked.push(source);
    const held = this.held;
    this.held = null;
    if (held !== null) await held;
    if (this.broken) throw new Error("the runtime did not answer");
    const key = this.keys[source] as VoiceKey;
    return key.state === "found" && this.source === source ? { ...key, state: "ready" } : key;
  };
  choose = async (source: VoiceSource): Promise<void> => {
    if (this.refuse !== null) throw new Error(this.refuse);
    this.source = source;
  };
  storeKey = async (variable: string, key: string): Promise<void> => {
    if (this.refuse !== null) throw new Error(this.refuse);
    this.stored.push([variable, key]);
    for (const found of Object.values(this.keys)) if (found.variables[0] === variable) found.state = "found";
  };
  models = async (source: VoiceSource): Promise<VoiceModels> => {
    this.checkedModels.push(source);
    if (this.broken) throw new Error("the runtime did not answer");
    return this.missing;
  };
  watchDownload = (heard: (at: { done: number; total: number } | null) => void): void => void this.watchers.push(heard);
  download = (source: VoiceSource): Promise<void> => {
    this.downloadedFor.push(source);
    this.downloads++;
    return new Promise((ok, bad) => (this.ended = { ok, bad }));
  };
  /** Every window hears a download, whichever started it. */
  progress(done: number, total: number): void {
    for (const heard of this.watchers) heard({ done, total });
  }
  finish(): void {
    this.missing = { missingBytes: 0, problem: null };
    for (const heard of this.watchers) heard(null);
    this.ended?.ok();
  }
  fail(why: string): void {
    for (const heard of this.watchers) heard(null);
    this.ended?.bad(new Error(why));
  }
  /** Holds the next key answer until the returned function runs. */
  holdKey(): () => void {
    let release = (): void => {};
    this.held = new Promise((done) => (release = done));
    return release;
  }
}

export const settle = (): Promise<void> => new Promise((done) => setTimeout(done, 0));
export const text = (selector: string): string => document.querySelector(selector)?.textContent?.trim() ?? "";
export const button = (name: string): HTMLButtonElement => {
  const found = [...document.querySelectorAll("button")].find((node) => node.textContent?.trim() === name);
  if (found === undefined) throw new Error(`no button named ${name}`);
  return found;
};
