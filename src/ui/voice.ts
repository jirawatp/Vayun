import { takesDictation, type OverlayState } from "../core/overlayState";
import type { VoiceSetupApi } from "./voiceChecklist";
import type { Language } from "../settings/api";

/** A locale, or where to read the current one: "My language" can change while the bar is open. */
export type Locale = string | (() => string);
const localeNow = (locale: Locale): string => (typeof locale === "string" ? locale : locale());

/** Each picked language's region when the system's own locale is another language. */
const REGIONS: Record<Exclude<Language, "auto">, string> = {
  en: "en-US",
  th: "th-TH",
  "zh-CN": "zh-CN",
  ja: "ja-JP",
  ko: "ko-KR",
  es: "es-ES",
  fr: "fr-FR",
  de: "de-DE",
};

/**
 * The locale speech recognition listens in: the system's for Automatic, as before; for a picked language the system's
 * own when it is that language (English as in en-GB keeps its region), else the language's usual one. Chinese is
 * always zh-CN: the pick is Simplified Chinese.
 */
export function speechLocale(language: Language | undefined, system: string): string {
  if (language === undefined || language === "auto") return system;
  if (language === "zh-CN") return REGIONS[language];
  return system.split("-")[0]?.toLowerCase() === language ? system : REGIONS[language];
}

/** Something that turns speech into text. The bar does not care which engine it is. */
export interface SpeechSource {
  readonly available: boolean;
  /**
   * `ended` hears listening that stopped on its own, with why. A lasting stop leaves the source unavailable; after a
   * passing one it stays available, and the next `start` tries again.
   */
  start(onText: (text: string, final: boolean) => void, ended?: (reason: string) => void): void;
  stop(): void;
  /** Checks again whether it works, after My language changed; a source that does not depend on it has none. */
  refresh?(): Promise<void>;
}

/** How `voice-ended` arrives from the app: `lasting` waits for a change in System Settings, `passing` may go away. */
export interface VoiceStopped {
  reason: string;
  kind: "lasting" | "passing";
}

/** What the bar shows about voice: whether it works, why not, and why listening stopped on its own. */
export interface VoiceInfo {
  readonly available: boolean;
  /** What the bar calls this listener; plain "dictation" without one. */
  readonly name?: string | undefined;
  readonly reason?: string | null;
  readonly stopped?: string | null;
  /** A spoken task too short to run on its own, kept in the entry: what to do with it. */
  readonly held?: string | null;
  /** True where speech is turned into text on this computer only; the web view's recogniser may send it to its maker. */
  readonly onDevice?: boolean | undefined;
  /** Sets cloud voice up; none where it does not run. */
  readonly setup?: VoiceSetupApi | null;
}

export const VOICE_UNAVAILABLE = "Voice is not available here";
const NOT_STARTED = "Dictation did not start. Turn the mic off and on to try again. You can type instead.";

export interface VoiceSink {
  heard(text: string): void;
  submit(text: string): void;
  /** A finished sentence too short to run as a task was put in the entry instead: draw the bar again. */
  held?(text: string): void;
  /** Listening stopped on its own: draw the bar again so it shows why. */
  ended?(reason: string): void;
}

const CJK = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}]/gu;

/**
 * True for a spoken task too short to run without a look: one word, or two characters or fewer of Chinese, Japanese
 * or Korean (a character counts as half a word). A task names something to do and what to do it to. A recognizer
 * listening in the wrong language turned a whole English sentence into "英语" (2 characters), which then ran.
 */
export function tooShortToRun(text: string): boolean {
  const plain = text.replace(/[\p{P}\p{S}]/gu, " ");
  const characters = plain.match(CJK)?.length ?? 0;
  const words = plain.replace(CJK, " ").split(/\s+/).filter((word) => word !== "").length;
  return words + characters / 2 < 1.5;
}

export const heldNote = (text: string): string =>
  `Heard \u201c${text}\u201d. That is short for a task: press Run to run it, or say or type more.`;

/**
 * Listens exactly while the bar takes dictation (`takesDictation`); a finished sentence runs, unless it is too short
 * to be a task: then it stays in the entry, with a note, for the person to run or change.
 */
export class VoiceLink {
  private session: symbol | null = null;
  private heldText: string | null = null;

  constructor(
    private readonly source: SpeechSource,
    private readonly sink: VoiceSink,
  ) {}

  get available(): boolean {
    return this.source.available;
  }

  /** The note for a spoken task kept in the entry, or null. */
  get held(): string | null {
    return this.heldText === null ? null : heldNote(this.heldText);
  }

  /** Listening starts over, if it is wanted: in the language as it is now, and after a stop for the old one. */
  relisten(state: OverlayState): void {
    if (this.session !== null) this.source.stop();
    this.session = null;
    this.update(state);
  }

  update(state: OverlayState): void {
    const wanted = this.source.available && takesDictation(state);
    if (wanted === (this.session !== null)) return;
    // A final result can arrive after stop(), even after cancelling the preview restarted dictation.
    const session = wanted ? Symbol() : null;
    this.session = session;
    this.heldText = null;
    if (session !== null) {
      this.source.start(
        (text, final) => { if (this.session === session) this.onText(text, final); },
        // The session stays set: no new start until the panel closes or the mic is turned off and on, so a
        // passing stop is tried again when the person asks, not in a loop. A lasting one makes the source unavailable.
        (reason) => { if (this.session === session) this.sink.ended?.(reason); },
      );
    } else this.source.stop();
  }

  private onText(text: string, final: boolean): void {
    this.heldText = null;
    if (!final) return this.sink.heard(text);
    const said = text.trim();
    if (said === "") return;
    if (!tooShortToRun(said)) return this.sink.submit(said);
    this.heldText = said;
    this.sink.heard(said);
    this.sink.held?.(said);
  }
}

interface RecognitionResult {
  isFinal: boolean;
  0: { transcript: string };
}
interface Recognition {
  continuous: boolean;
  interimResults: boolean;
  lang: string;
  onresult: ((event: { resultIndex: number; results: ArrayLike<RecognitionResult> }) => void) | null;
  onend: (() => void) | null;
  start(): void;
  stop(): void;
}
type RecognitionClass = new () => Recognition;

/** The web view's own speech recognition, where the platform provides it. */
export class WebSpeechSource implements SpeechSource {
  private recognition: Recognition | null = null;
  private readonly Recognition: RecognitionClass | undefined;

  constructor(
    scope: Record<string, unknown> = window as unknown as Record<string, unknown>,
    private readonly locale: Locale = () => navigator.language,
  ) {
    this.Recognition = (scope["SpeechRecognition"] ?? scope["webkitSpeechRecognition"]) as RecognitionClass | undefined;
  }

  get available(): boolean {
    return this.Recognition !== undefined;
  }

  start(onText: (text: string, final: boolean) => void): void {
    if (this.Recognition === undefined) return;
    const recognition = new this.Recognition();
    recognition.continuous = false;
    recognition.interimResults = true;
    recognition.lang = localeNow(this.locale);
    recognition.onresult = (event) => {
      let text = "";
      let final = false;
      for (let i = 0; i < event.results.length; i++) {
        const result = event.results[i] as RecognitionResult;
        text += result[0].transcript;
        final ||= result.isFinal;
      }
      onText(text, final);
    };
    recognition.onend = () => {
      if (this.recognition === recognition) recognition.start();
    };
    this.recognition = recognition;
    try {
      recognition.start();
    } catch {
      this.recognition = null;
    }
  }

  stop(): void {
    const recognition = this.recognition;
    this.recognition = null;
    recognition?.stop();
  }
}

/** What the native listener needs from the desktop shell. */
export interface VoiceShell {
  invoke(command: string, args?: Record<string, unknown>): Promise<unknown>;
  listen(event: string, handler: (payload: unknown) => void): () => void;
}

/** Whether the native listener works here, and if not, why (from `voice_status`). */
export interface VoiceStatus {
  available: boolean;
  reason: string | null;
}

/**
 * The app's own listener (macOS): the microphone and the system speech recogniser, on this Mac only.
 * WKWebView's speech recognition gives no text inside the app, so on macOS this replaces `WebSpeechSource`.
 */
export class NativeSpeechSource implements SpeechSource, VoiceInfo {
  readonly name = "Mac dictation";
  readonly onDevice = true;
  private unlisten: (() => void)[] = [];
  private stoppedWhy: string | null = null;

  constructor(
    private readonly shell: VoiceShell,
    private status: VoiceStatus,
    private readonly locale: Locale,
  ) {}

  get available(): boolean {
    return this.status.available;
  }

  /** Why voice is not available, for the greyed-out mic. */
  get reason(): string | null {
    return this.status.reason;
  }

  /** Why listening last stopped on its own (Dictation off, no microphone), or null since it started again. */
  get stopped(): string | null {
    return this.stoppedWhy;
  }

  start(onText: (text: string, final: boolean) => void, ended?: (reason: string) => void): void {
    this.stop();
    this.stoppedWhy = null;
    this.unlisten = [
      this.shell.listen("voice-text", (payload) => {
        const heard = payload as { text: string; final: boolean };
        onText(heard.text, heard.final);
      }),
      this.shell.listen("voice-ended", (payload) => {
        const { reason, kind } = payload as VoiceStopped;
        this.stoppedWhy = reason;
        // Anything but a named passing stop is taken as lasting: greying the mic out is the safe side.
        if (kind !== "passing") this.status = { available: false, reason };
        this.stop();
        ended?.(reason);
      }),
    ];
    const session = this.unlisten;
    this.shell.invoke("voice_start", { locale: localeNow(this.locale) }).catch(() => {
      console.warn("Vayun could not start dictation.");
      if (this.unlisten !== session) return;
      this.stoppedWhy = NOT_STARTED;
      this.stop();
      ended?.(NOT_STARTED);
    });
  }

  /** Asks again whether listening works here, in the locale as it is now (My language changed in Settings). */
  async refresh(): Promise<void> {
    try {
      this.status = (await this.shell.invoke("voice_status", { locale: localeNow(this.locale) })) as VoiceStatus;
    } catch (error) {
      this.status = { available: false, reason: String(error) };
    }
    this.stoppedWhy = null;
  }

  stop(): void {
    if (this.unlisten.length === 0) return;
    for (const unlisten of this.unlisten) unlisten();
    this.unlisten = [];
    void this.shell.invoke("voice_stop").catch(() => {});
  }
}

/** The listener for this platform: the app's own on macOS, the webview's elsewhere. */
export async function speechSourceFor(platform: string, shell: VoiceShell | null, locale: Locale): Promise<SpeechSource & VoiceInfo> {
  if (platform !== "mac" || shell === null) return new WebSpeechSource(undefined, locale);
  try {
    const status = (await shell.invoke("voice_status", { locale: localeNow(locale) })) as VoiceStatus;
    return new NativeSpeechSource(shell, status, locale);
  } catch (error) {
    return new NativeSpeechSource(shell, { available: false, reason: String(error) }, locale);
  }
}
