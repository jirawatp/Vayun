import type { OverlayState, View } from "../core/overlayState";
import type { ModelRef } from "../core/modelRef";
import type { OverlayMode } from "../core/protocol";
import type { Platform } from "../core/shortcuts";
import type { VoiceSource } from "../ui/voiceChecklist";
import type { VoiceReach } from "../ui/voiceReach";

/** Where the bar opens: the top of the screen, or under the tray icon. */
export type Appearance = "pill" | "popover";

/** A realtime model that can take the configured model's seat; `gemini-live` is "Streaming" in the window. */
export type BrainId = "qwen-omni" | "gemini-live";

/** What decides desktop tasks: the configured `model`, or a realtime model. */
export type TaskModel = "configured" | BrainId;

/** "My language": the language the person speaks and types in, as a tag; "auto" lets each model guess (src-tauri/src/language.rs). */
export type Language = "auto" | "en" | "th" | "zh-CN" | "ja" | "ko" | "es" | "fr" | "de";

/** Mirrors `Settings` in src-tauri/src/settings.rs. */
export interface Settings {
  model: ModelRef;
  /** The Custom provider's server; `null` until one is entered. Kept while another provider is in use. */
  customAddress: string | null;
  /** Off ("configured") until picked here; the core refuses a realtime model in Private mode and without its key. */
  taskModel: TaskModel;
  appearance: Appearance;
  showMascot: boolean;
  /** Where a task goes once it is sent: the steady pill, or the full panel. */
  defaultView: View;
  /** The mode the person last picked in the overlay, which starts in it. */
  mode: OverlayMode;
  micOn: boolean;
  confirmRisky: boolean;
  confirmAll: boolean;
  /** Pause before a click or keystroke when you have just used the mouse or keyboard. */
  pauseOnInput: boolean;
  /** Allow spoken approvals only after the person explicitly opts in. */
  voiceApprovals: boolean;
  /** The voice the person picked. A null choice always keeps cloud voice off. */
  voiceSource: VoiceSource | null;
  /** Where the person left cloud voice's switch; null until they click it. The core resets it with another voice. */
  voiceOn: boolean | null;
  /** The picture boxes ticked for each provider. The core forgets them in Private mode. */
  voicePictures: OverlayState["voicePictures"];
  /** Start a spoken task on the first words of a sentence. Off by default: it can act on half-heard words. */
  earlyStart: boolean;
  /** Sent with each request and with cloud voice turned on; local speech recognition listens for it. */
  language: Language;
  /** Windows only. Send input directly to supported app controls. */
  backgroundInput: boolean;
  /** Windows only. Work from pictures of the window in front: no accessibility call and no background input. */
  pixelsOnly: boolean;
  /** The agent sees and acts only in `privateApp`, and nothing is written to History. */
  privateMode: boolean;
  /** The app Private mode shares, as computer-use names it; `null` until one is picked. */
  privateApp: string | null;
  keepHistory: boolean;
  mcpEnabled: boolean;
  mcpApprovals: boolean;
  /** Enable the saved decision model for the client's MCP plans. */
  localDecisionModel: boolean;
  /** "builtin" is offline. A decision provider has its own model and credentials. */
  decisionProvider: string;
  decisionModel: string;
  decisionAddress: string;
  /** Separate, default-off consent for window images in explicit choice steps. */
  decisionVision: boolean;
  shortcuts: Record<string, string>;
  /** Draw each button's shortcut on it in the overlay. */
  showShortcutHints: boolean;
  /** Ask GitHub once a day whether a newer release exists. */
  checkUpdates: boolean;
  /** Whether the setup window was shown. The core never lets a save take it back. */
  setupSeen: boolean;
}

export interface HistoryItem {
  atMs: number;
  request: string;
  mode: string;
  outcome: string;
  summary: string;
  steps: number;
  /** How long the task took. Absent on entries written before durations were kept. */
  durationMs?: number | null;
}

/** The variable a provider's key lives in, or null when it needs none, and whether a key was found. */
export interface KeyStatus {
  variable: string | null;
  found: boolean;
  /** Where the key is; an environment variable wins over a saved key. Null without a key. */
  source: "environment" | "keychain" | null;
  /** Whether VAYUN_API_BASE gives an address for a provider without one of its own. */
  addressFound: boolean;
  /** Whether that address is plain http on another computer. */
  addressOpen?: boolean;
}

/** Whether a realtime model can be picked (`brain_status`, src-tauri/src/brain.rs): variable names only, never a value. */
export interface BrainStatus {
  available: boolean;
  missing: string[];
  /** What it may spend before it stops, in dollars, until the agent restarts. */
  capUsd: number;
}

/** Whether the fast local model is on, or why not: the `--doctor` check's line (src-tauri/src/doctor.rs). */
export interface LocalModelStatus {
  status: "ok" | "warn" | "missing";
  text: string;
  /** Where to read how to turn it on, or null when it is on. */
  fix: string | null;
}

export interface UpdateStatus {
  current: string;
  /** The newer release the last check found, and the download for this system. */
  available: { version: string; url: string } | null;
}

/** Mirrors `AppNotes` in src-tauri/src/notes.rs. */
export interface AppNotes {
  neverSend: boolean;
  apps: { app: string; notes: string[] }[];
}

/** The notes kept for one app at a time. Each change returns all notes; a refused one rejects with the reason. */
export interface NotesApi {
  appNotes(): Promise<AppNotes>;
  addAppNote(app: string, note: string): Promise<AppNotes>;
  removeAppNote(app: string, index: number): Promise<AppNotes>;
  setNeverSendNotes(on: boolean): Promise<AppNotes>;
}

/** Everything the Settings window needs from the core. */
export interface SettingsApi extends NotesApi {
  load(): Promise<Settings>;
  /** Rejects with a message a person can read. */
  save(settings: Settings): Promise<void>;
  bindings(): Promise<Record<string, string>>;
  platform(): Platform;
  /** Whether the agent is part of this program, as in the Windows app. It asks before every step. */
  native(): boolean;
  history(): Promise<HistoryItem[]>;
  clearHistory(): Promise<void>;
  keyStatus(provider: string): Promise<KeyStatus>;
  brainStatus(): Promise<Record<BrainId, BrainStatus>>;
  /** Keeps the key in the system keychain. It is never written to a file. */
  storeKey(variable: string, key: string): Promise<void>;
  /** Only the dedicated decision credential for this destination. The value is never returned. */
  decisionKeyStatus(provider: string, address: string): Promise<boolean>;
  storeDecisionKey(provider: string, address: string, key: string): Promise<void>;
  /** Decisions calls the draft model. Other providers check credentials only. An empty key uses the saved key. */
  testDecisionKey(provider: string, address: string, key: string, model: string): Promise<void>;
  updateStatus(): Promise<UpdateStatus>;
  /** Opens the newer release's download in the browser. */
  openUpdate(): Promise<void>;
  /** The apps that are running now. Rejects with a message a person can read. */
  runningApps(): Promise<string[]>;
  /** What cloud voice can do in this build. */
  voiceReach(source: VoiceSource | null): Promise<VoiceReach>;
  /** Takes several seconds: the check starts the agent's runtime. */
  localModelStatus(): Promise<LocalModelStatus>;
  /** Whether the system has Vayun's login item switched on. Rejects with a message a person can read. */
  startAtLogin(): Promise<boolean>;
  /** Adds or removes the login item. Rejects with a message a person can read. */
  setStartAtLogin(on: boolean): Promise<void>;
}
