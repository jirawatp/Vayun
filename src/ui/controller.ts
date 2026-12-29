import {
  adoptedRequest,
  canAllow,
  canRunForReal,
  guideAnswer,
  initialState,
  isRunning,
  reduce,
  takesDictation,
  takesSteering,
  type OverlayInput,
  type OverlayState,
  type Preferences,
  type Chosen,
  type VoicePictures,
} from "../core/overlayState";
import { OVERLAY_UI, agentMode, isVoiceEar, type AgentCommand, type AgentEvent, type OverlayMode, type VoiceEar, type VoiceOffWhy, type VoiceProvider } from "../core/protocol";
import type { AgentTransport } from "../transport/transport";
import type { Intent, Pane, PanelIntent } from "../core/intent";
import { routeRemote, type RemoteRequest } from "../core/remoteRouter";
import { tooLong } from "../core/requestLimit";
import { routeShortcut } from "../core/shortcutRouter";
import { aboutQuestion, answerRefusal, notStarted, steerRefusal, unreadAlert } from "../core/voiceRefusal";
import { reasonOf } from "./voiceChecklist";

const TICK_MS = 1000;
/** How long the bar shows how a task ended before it settles; a stopped task's notice then goes away. */
export const NOTICE_MS = 4000;
/** How long the pill shows what voice could not pass on. */
export const VOICE_ALERT_MS = 4000;
/** How long a voice that started with the bar may take to connect before dictation gets the microphone back. */
export const VOICE_CONNECT_MS = 10_000;
/** How long the voice switch waits for the picture boxes to be saved. Later, the core compares what it has. */
export const PICTURES_SAVE_MS = 3000;
/** Said when a spoken request finds words in the box: they are the person's, and stay. */
export const DRAFT_KEPT = "Run or clear the text in the box, then say it again";

/** Saves cloud voice as the person leaves it. `on(null)`: turned off, so it does not start with the bar. */
export interface VoiceKeeper {
  on: (source: VoiceEar | null) => Promise<void>;
  pictures: (source: VoiceEar, pictures: VoicePictures) => Promise<void>;
}

export interface ControllerDeps {
  transport: AgentTransport;
  render: (state: OverlayState) => void;
  clock: () => number;
  newTaskId: () => string;
  /** Shows the Settings window on a pane; the overlay itself does not change. */
  openPane: (pane: Pane) => void;
  /** Tells the core the overlay did not take up another agent's waiting request, so that agent hears it now. */
  declineRemote?: (request: string) => void;
  /** Keeps the speaker button's choice for the next start. */
  saveVoiceSound?: (on: boolean) => void;
  /** The cloud voice that starts when the person opens the bar, or null for dictation. */
  voiceOnOpen?: () => Promise<VoiceProvider | null>;
  keepVoice?: VoiceKeeper | undefined;
  /** Saves the mode the person picked, for the next start. */
  keepMode?: ((mode: OverlayMode) => Promise<void>) | undefined;
  preferences?: Preferences;
}

type VoiceSwitch = Extract<Intent, { type: "toggleLiveVoice" }>;

/** An alert about a question goes with it: the next line on the pill is about something else. */
function withoutStaleAlert(before: OverlayState, next: OverlayState): OverlayState {
  if (!aboutQuestion(next.voiceAlert) || before.confirm === null || next.confirm?.id === before.confirm.id) return next;
  return reduce(next, { type: "ui/voiceAlertExpired", text: next.voiceAlert });
}

/** What a follow-up tells the agent about the task before it: the last turn kept, and its id if that is another one. */
function recap(state: OverlayState): { previous_request: string; previous_summary: string; previous_task?: string } {
  const turn = state.turns.at(-1);
  if (turn === undefined) throw new Error("A follow-up needs an earlier turn");
  const named = turn.task === state.task ? {} : { previous_task: turn.task };
  return { previous_request: turn.request, previous_summary: turn.summary, ...named };
}

const soundField = (state: OverlayState): { voice_sound?: false } => (state.voiceSound ? {} : { voice_sound: false });

/** A running task shows its time, and an ended one stays fresh for `NOTICE_MS`. */
const needsClock = (state: OverlayState): boolean => isRunning(state.phase) || state.fresh;

/** Joins the three parts: intents and agent events go into the reducer; the result is drawn. */
export class Controller {
  private state: OverlayState;
  private clientQuestion: Extract<AgentEvent, { type: "confirm" }> | null = null;
  private closingVoice = false;
  /** The person turned cloud voice off with its switch: opening the bar does not turn it on until they do. */
  private voiceDeclined = false;
  /** Set while cloud voice was last started by the bar, not by its switch: when it ends, dictation listens again. */
  private barVoice: "connecting" | "connected" | null = null;
  /** Runs from that start until the voice connects. */
  private connectTimer: ReturnType<typeof setTimeout> | null = null;
  /** The bar was opened again before the bridge said the last voice is off: the voice starts once it is. */
  private reopened = false;
  /** When the task shown last ended, while the bar still shows it fresh. */
  private endedAt: number | null = null;
  private readonly unsubscribe: () => void;
  /** Runs while `needsClock`: at rest nothing wakes the page. */
  private ticker: ReturnType<typeof setInterval> | null = null;
  private voiceAlertTimer: ReturnType<typeof setTimeout> | null = null;
  /** The saves of the picture boxes still on their way. */
  private savingPictures: Promise<void> | null = null;
  /** The switch turned on that waits for them. Nothing has been sent for it yet. */
  private waitingSwitch: VoiceSwitch | null = null;

  constructor(private readonly deps: ControllerDeps) {
    this.state = initialState(deps.preferences ?? {});
    this.unsubscribe = deps.transport.onEvent((event) => {
      if (this.routeQuestion(event)) return;
      if (this.closingVoice && event.type.startsWith("voice_")) return;
      // The GPT-Live preview is for conversation only, including when a typed task is running.
      if (this.state.liveVoice.provider === "gpt-live" && (event.type === "voice_request" || event.type === "voice_steer")) return;
      this.apply(event);
      if (event.type === "voice_alert" && this.state.voiceAlert === event.text) this.expireVoiceAlert(event.text);
      if (event.type === "voice_request") {
        // Without the words heard it is a draft to look at, whatever else it says: it can never run by itself.
        if (event.heard === "") this.spokenDraft(event);
        else this.spoken(event.text, event.submit, event.early);
      }
      if (event.type === "voice_steer") this.spokenSteer(event.task, event.text);
      if (event.type === "voice_answer") this.spokenAnswer(event.task, event.id, event.allow);
      if (event.type === "live_voice") this.followVoice(event);
    });
    deps.render(this.state);
  }

  get current(): OverlayState {
    return this.state;
  }

  /** The global hotkey: opens the panel and takes the keyboard, or lets go of it again. */
  toggle(): void {
    const intent = routeShortcut("toggle", this.state);
    if (intent !== null) this.handle(intent);
  }

  handle(intent: Intent): void {
    this.dispatch(intent, true);
  }

  /** A remote start prepares a fresh prompt and submits it in one turn.
   * Keep the visible bar in place between tasks. Submit still draws before
   * sending, and all incoming agent events have their own normal render. */
  handleRemote(request: RemoteRequest): void {
    const { phase, focused, typed, draft, liveVoice, voiceNext, hands, sharing } = this.state;
    const batch = (request.type === "run_task" || request.type === "drive") &&
      !!request.request && request.text.trim() !== "" &&
      (phase === "idle" || phase === "done" || phase === "failed" || phase === "stopped") &&
      !focused && !typed && draft === "" && hands === null && sharing.kind === "all" &&
      !liveVoice.on && !liveVoice.opening && !this.closingVoice && this.barVoice === null && voiceNext === null;
    for (const intent of routeRemote(request, this.state)) this.dispatch(intent, !batch);
  }

  private dispatch(intent: Intent, renderPreparation: boolean): void {
    switch (intent.type) {
      case "open":
        return this.open(intent.remote === true, renderPreparation);
      case "close":
        return this.apply({ type: "ui/close" });
      case "submit":
        return this.submit(intent.text, false, intent.remote);
      case "drive":
        return this.submit(intent.text, true, intent.remote);
      case "declineRemote":
        return this.deps.declineRemote?.(intent.request);
      case "stop":
        return this.stop();
      case "pause":
        return this.sendForTask((task) => ({ type: "pause", task }));
      case "resume":
        return this.sendForTask((task) => ({ type: "resume", task }));
      case "toggleMic":
        return this.apply({ type: "ui/toggleMic" });
      case "toggleLiveVoice":
        return this.switchVoice(intent);
      case "cancelVoiceQueue":
        return this.deps.transport.send({ type: "voice_queue_cancel" });
      case "setMode":
        return this.setMode(intent.mode, intent.remote === true, renderPreparation);
      case "answer":
        return this.answer(intent.allow);
      case "picture":
        return this.apply({ type: intent.shown ? "ui/pictureShown" : "ui/pictureFailed", id: intent.id });
      case "seen":
        return this.apply({ type: "ui/partSeen", id: intent.id, part: intent.part });
      case "guideNext":
        return this.guideNext();
      case "setPreferences":
        return this.setPreferences(intent.chosen);
      case "dismiss":
        return this.apply({ type: "ui/dismiss" }, renderPreparation);
      case "retry":
        return this.retry();
      case "openPane":
        return this.deps.openPane(intent.pane);
      default:
        return this.handlePanel(intent);
    }
  }

  private handlePanel(intent: PanelIntent): void {
    switch (intent.type) {
      case "typed":
        return this.apply({ type: "ui/typed", text: intent.text });
      case "toggleVoiceSound":
        return this.toggleVoiceSound();
      case "keepPictures":
        return this.keepPictures(intent.provider, intent.pictures);
      case "toggleDrawer":
        return this.apply({ type: "ui/toggleDrawer", drawer: intent.drawer });
      case "reuse":
        return this.apply({ type: "ui/reuse", text: intent.text });
      case "runForReal":
        return this.runForReal();
    }
  }

  /** Words heard so far, shown in the bar before they are run. */
  hear(text: string): void {
    this.apply({ type: "heard", task: "", text, final: false });
  }

  dispose(): void {
    this.clientQuestion = null;
    this.closeVoice("closing");
    this.unsubscribe();
    this.stopClock();
    if (this.voiceAlertTimer !== null) clearTimeout(this.voiceAlertTimer);
  }

  /** The newest alert gets its own full time; an older timer would clear the same words early. */
  private expireVoiceAlert(text: string): void {
    if (this.voiceAlertTimer !== null) clearTimeout(this.voiceAlertTimer);
    this.voiceAlertTimer = setTimeout(() => {
      this.voiceAlertTimer = null;
      this.apply({ type: "ui/voiceAlertExpired", text });
    }, VOICE_ALERT_MS);
  }

  /** Shows what voice could not do, for its usual time. */
  private alertVoice(text: string): void {
    this.apply({ type: "voice_alert", text });
    if (this.state.voiceAlert === text) this.expireVoiceAlert(text);
  }

  private apply(input: OverlayInput, render = true): void {
    const next = withoutStaleAlert(this.state, reduce(this.state, input));
    if (next === this.state) return;
    if (next.task !== this.state.task || !isRunning(next.phase)) this.clientQuestion = null;
    // A stopped task's notice closes the overlay for voice as going idle does: it shows no listening.
    const closing = next.phase === "idle" || next.phase === "stopped";
    const closed = this.state.phase !== "idle" && this.state.phase !== "stopped" && closing;
    if (next.fresh && !this.state.fresh) this.endedAt = this.deps.clock();
    if (needsClock(next) !== needsClock(this.state)) {
      this.stopClock();
      if (needsClock(next)) this.ticker = setInterval(() => this.tick(), TICK_MS);
    }
    this.state = next;
    if (render) this.deps.render(next);
    // A closed overlay shows nothing: cloud voice does not listen unseen. The bridge says when it is off.
    if (closed) this.closeVoice("overlay_closed");
  }

  private open(remote: boolean, render: boolean): void {
    this.apply({ type: "ui/open" }, render);
    if (remote) return;
    this.reopened = this.closingVoice && this.state.liveVoice.on;
    void this.startVoice();
  }

  /**
   * What the bridge says of the voice. A slow bridge may still answer for an earlier opening ("on", then "off") before
   * the last one, so only the switch ends `barVoice`.
   */
  private followVoice({ on, connected }: Extract<AgentEvent, { type: "live_voice" }>): void {
    if (on) this.refuseLateVoice();
    // A cold bridge says "off" before it takes the request up: the voice is still opening then.
    if (this.state.liveVoice.opening) return;
    if (on && !connected) return this.limitConnecting();
    this.stopConnectTimer();
    if (this.barVoice !== null) this.barVoice = on ? "connected" : "connecting";
    if (!on) this.voiceEnded();
  }

  /** Turned on just before the overlay closed: it does not listen unseen either. */
  private refuseLateVoice(): void {
    if (this.state.phase !== "idle" && !this.closingVoice) return;
    this.deps.transport.send({ type: "set_live_voice", on: false, why: "overlay_closed" });
  }

  private limitConnecting(): void {
    if (this.barVoice !== "connecting" || this.connectTimer !== null) return;
    this.connectTimer = setTimeout(() => this.giveUpVoice(), VOICE_CONNECT_MS);
  }

  private voiceEnded(): void {
    if (this.barVoice !== null && this.state.micTaken && this.state.phase !== "idle") this.apply({ type: "ui/toggleMic" });
    const { reopened } = this;
    this.reopened = false;
    if (reopened) void this.startVoice();
  }

  private stopConnectTimer(): void {
    if (this.connectTimer !== null) clearTimeout(this.connectTimer);
    this.connectTimer = null;
  }

  private giveUpVoice(): void {
    this.closeVoice("not_connected");
    this.apply({ type: "ui/voiceNotConnected" });
    this.voiceEnded();
  }

  /** Whether cloud voice may take over from dictation: it listens, and nothing was said to it yet. */
  private awaitsVoice(): boolean {
    const { liveVoice, sharing, draft } = this.state;
    return !this.voiceDeclined && takesDictation(this.state) && liveVoice.opening === undefined && sharing.kind === "all" && draft === "";
  }

  /** Turns on the voice that starts with the bar, if there is one and dictation still waits for the first word. */
  private async startVoice(): Promise<void> {
    const { voiceOnOpen } = this.deps;
    if (voiceOnOpen === undefined || !this.awaitsVoice()) return;
    try {
      const provider = await voiceOnOpen();
      if (provider === null || !this.awaitsVoice()) return;
      const { task: screen, idle: screenIdle } = this.picturesFor(provider);
      this.toggleLiveVoice({ type: "toggleLiveVoice", provider, screen, screenIdle });
      this.barVoice = "connecting";
      this.limitConnecting();
    } catch {
      console.error("Vayun could not check whether cloud voice starts with the bar.");
    }
  }

  private picturesFor(provider: VoiceProvider): VoicePictures {
    return { task: false, idle: false, ...(isVoiceEar(provider) ? this.state.voicePictures[provider] : {}) };
  }

  /** The person's pick is kept for the next start. While a task runs, none is taken. */
  private setMode(mode: OverlayMode, remote: boolean, render: boolean): void {
    if (isRunning(this.state.phase)) return;
    this.apply({ type: "ui/setMode", mode }, render);
    if (!remote) this.saved(this.deps.keepMode?.(mode));
  }

  /** The person's own switch, which is kept, but not for the GPT-Live preview; a voice that started with the bar changes nothing kept. */
  private switchVoice(intent: VoiceSwitch): void {
    const { on, opening: before = on ? this.state.liveVoice.provider : undefined } = this.state.liveVoice;
    this.toggleLiveVoice(intent);
    const { opening } = this.state.liveVoice;
    if (isVoiceEar(before)) this.saved(this.deps.keepVoice?.on(null));
    if (isVoiceEar(opening)) this.saved(this.deps.keepVoice?.on(opening));
  }

  private keepPictures(provider: VoiceEar, pictures: VoicePictures): void {
    this.apply({ type: "ui/keepPictures", provider, pictures });
    const saving = this.deps.keepVoice?.pictures(provider, pictures);
    this.saved(saving);
    if (saving === undefined) return;
    const all: Promise<void> = Promise.allSettled([this.savingPictures, saving]).then(() => {
      if (this.savingPictures === all) this.savingPictures = null;
    });
    this.savingPictures = all;
  }

  private saved(done: Promise<void> | undefined): void {
    const say = (reason: string): void => this.apply({ type: "ui/unsaved", reason });
    done?.then(() => say(""), (error: unknown) => say(reasonOf(error)));
  }

  private closeVoice(why: VoiceOffWhy): void {
    this.stopConnectTimer();
    if (!this.state.liveVoice.opening && !this.state.liveVoice.on) return;
    const unsent = this.waitingSwitch !== null;
    this.waitingSwitch = null;
    if (this.state.liveVoice.opening) this.apply({ type: "ui/openingVoice", provider: null });
    // Keep rejecting delayed actions until the person explicitly switches on again.
    this.closingVoice = true;
    if (!unsent) this.deps.transport.send({ type: "set_live_voice", on: false, why });
  }

  /**
   * A driven task's steps come from another agent through MCP; Vayun's own agent runs none of them. `remote`:
   * the waiting request of another agent this starts; the start names it, or the core hears it was not taken up.
   * Only the person's own words change a running task's course; another agent's request never does.
   */
  private submit(text: string, driven: boolean, remote?: string, more: { early?: true } = {}, fromAgent = driven || remote !== undefined): void {
    // The words stay in the box, which says that they are too long. Those of another agent are the core's to refuse.
    if (!fromAgent && tooLong(this.state, text) !== "") return this.apply({ type: "ui/typed", text });
    if (!driven && remote === undefined && takesSteering(this.state)) return this.steer(text);
    const before = this.state;
    this.apply({ type: "ui/submit", task: this.deps.newTaskId(), text, at: this.deps.clock(), fromAgent });
    const { task, request, followUp, mode } = this.state;
    const taken = remote !== undefined && this.state !== before && task !== null && !followUp;
    if (remote !== undefined && !taken) this.deps.declineRemote?.(remote);
    if (this.state === before) return;
    // A request taken without a task is one Private mode held back until an app is picked.
    if (task === null) return this.deps.openPane("privacy");
    // Background goes as Act that leaves the app where it is (`agentMode`): the bridge's gate and pauses are Act's.
    // Said before every follow-up, which has no mode of its own: a bridge restarted since would run it in Act.
    if (followUp) this.deps.transport.send({ type: "set_mode", ...agentMode(mode) });
    const asked = taken ? { remote } : {};
    this.deps.transport.send(
      driven
        ? { type: "drive", task, text: request, ...agentMode(mode), ...asked }
        : followUp
          ? {
              type: "follow_up",
              task,
              text: request,
              ...recap(this.state),
              ui: [...OVERLAY_UI],
              ...more,
            }
          : { type: "start", task, text: request, ...agentMode(mode), ui: [...OVERLAY_UI], ...asked, ...more },
    );
  }

  /** Words typed while the task works: the agent takes them as its new instruction, in the same run. */
  private steer(text: string): void {
    const before = this.state;
    this.apply({ type: "ui/steer", text });
    const { steering } = this.state;
    if (this.state === before || steering === null) return;
    this.sendForTask((task) => ({ type: "follow_up", task, text: steering.text, steer: true, ui: [...OVERLAY_UI] }));
  }

  /**
   * Turning cloud voice on is for the person alone, with its switch or by opening the bar: never in Private mode, and
   * never while a task runs, when the agent's own clicks could reach the switch. Turning it off works at any time.
   */
  private toggleLiveVoice(intent: VoiceSwitch): void {
    const { provider, continuous } = intent;
    if (this.state.liveVoice.opening || this.state.liveVoice.on) {
      this.voiceDeclined = true;
      this.barVoice = null;
      return this.closeVoice("switch");
    }
    if (this.state.sharing.kind !== "all" || isRunning(this.state.phase)) return;
    if (provider === "gpt-live" && (continuous !== true || this.state.phase === "idle")) return;
    this.closingVoice = false;
    this.voiceDeclined = false;
    this.barVoice = null;
    this.apply({ type: "ui/openingVoice", provider: provider ?? "gemini" });
    if (this.savingPictures === null) return this.sendSwitch(intent);
    // A picture box ticked just before is still being saved. The core compares the two, and a later save would end the
    // conversation it began.
    this.waitingSwitch = intent;
    const go = (): void => {
      clearTimeout(late);
      if (this.waitingSwitch !== intent) return;
      // A task sent meanwhile: voice is never turned on while one runs.
      if (this.state.sharing.kind !== "all" || isRunning(this.state.phase)) return this.closeVoice("closing");
      this.waitingSwitch = null;
      this.sendSwitch(intent);
    };
    const late = setTimeout(go, PICTURES_SAVE_MS);
    void this.savingPictures.then(go);
  }

  private sendSwitch({ provider, screen, screenIdle }: VoiceSwitch): void {
    const pictures = isVoiceEar(provider) || provider === "gpt-live";
    this.deps.transport.send({
      type: "set_live_voice",
      on: true,
      ...(provider === "gpt-live" ? { voice_provider: provider, voice_continuous: true } : provider ? { voice_provider: provider } : {}),
      ...(pictures && screen === true ? { voice_screen: true } : {}),
      ...(pictures && screenIdle === true ? { voice_screen_idle: true } : {}),
      ...(isVoiceEar(provider) && this.state.voiceApprovals ? { voice_answers: true } : {}),
      ...soundField(this.state),
    });
  }

  /** Works at any time, also while a task runs. A line to no bridge would start one, so it goes only while voice is on. */
  private toggleVoiceSound(): void {
    this.apply({ type: "ui/toggleVoiceSound" });
    const { voiceSound, liveVoice } = this.state;
    this.deps.saveVoiceSound?.(voiceSound);
    // A switch that still waits takes the sound along when it goes.
    if (this.waitingSwitch !== null) return;
    if (liveVoice.on || liveVoice.opening) this.deps.transport.send({ type: "voice_sound", on: voiceSound });
  }

  /**
   * A task asked for aloud: the same path as typed text, so the same mode, sharing and questions. One that comes as the
   * bar has a task open is not lost in silence: voice sent it before it knew. The first words of a sentence are, for the
   * whole of it is still to come.
   */
  private spoken(text: string, submit: boolean, early?: true): void {
    if (this.closingVoice || !this.state.liveVoice.on || this.state.sharing.kind !== "all" || text.trim() === "") return;
    if (isRunning(this.state.phase)) return early ? undefined : this.alertVoice(notStarted(text));
    this.apply({ type: "ui/open" });
    if (submit) this.submit(text.trim(), false, undefined, early ? { early } : {});
    else this.apply({ type: "ui/draft", text: text.trim() });
  }

  /**
   * A request cloud voice only wrote down (`heard` is empty): it goes into an empty box for the person to check and
   * run. Nothing is sent, and words already in the box, typed or drafted, stay as they are.
   */
  private spokenDraft({ text, submit, early }: Extract<AgentEvent, { type: "voice_request" }>): void {
    const { draft, hands, liveVoice, phase, sharing } = this.state;
    if (submit || early || this.closingVoice || !liveVoice.on || !liveVoice.connected || sharing.kind !== "all") return;
    const words = text.trim();
    if (words === "" || draft.trim() === words) return;
    if (isRunning(phase) || hands !== null) return this.alertVoice(notStarted(words));
    if (draft.trim() !== "") return this.alertVoice(DRAFT_KEPT);
    this.apply({ type: "ui/open" });
    this.apply({ type: "ui/draft", text: words });
  }

  /**
   * A change said aloud while the task runs: the same path as typed words, so one at a time, kept with the task. When it
   * does not go, voice hears why at once.
   */
  private spokenSteer(task: string, text: string): void {
    if (this.closingVoice || !this.state.liveVoice.on) return;
    const words = text.trim();
    const why = steerRefusal(this.state, task, words);
    if (why === null) this.steer(words);
    else this.deps.transport.send({ type: "voice_refused", task, what: "steer", why });
  }

  /**
   * A yes or no said aloud to the open question, with "Approve confirmations by voice" on: the same path as its
   * buttons, so the same checks (its picture on screen, no new instruction on its way), and only for that question. When
   * it does not count, voice hears why at once, and a question still to be read is put in front of the person.
   */
  private spokenAnswer(task: string, id: string, allow: boolean): void {
    const { provider } = this.state.liveVoice;
    if (this.closingVoice || !this.state.liveVoice.on || !isVoiceEar(provider)) return;
    const why = answerRefusal(this.state, task, id, allow);
    if (why === null) return this.answer(allow);
    this.deps.transport.send({ type: "voice_refused", task, what: "answer", id, why });
    if (why !== "look") return;
    this.apply({ type: "ui/review" });
    this.alertVoice(unreadAlert(this.state));
  }

  private stop(): void {
    if (isRunning(this.state.phase)) this.sendForTask((task) => ({ type: "stop", task }));
    this.apply({ type: "ui/stop" });
  }

  /** Hold the local prompt only while the originating tool call has its own form open. */
  private routeQuestion(event: AgentEvent): boolean {
    const state = this.state;
    if (!("task" in event) || event.task !== state.task || !isRunning(state.phase)) return false;
    if (event.type === "confirm") {
      this.clientQuestion = null;
      if (event.client_form && state.fromAgent && state.sharing.kind === "all" && state.phase !== "paused" &&
          event.preview === undefined && event.screen_text === undefined && event.target === undefined) {
        this.clientQuestion = event;
        return true;
      }
    }
    const question = this.clientQuestion;
    if (question === null || question.task !== event.task) return false;
    if (event.type === "paused") {
      this.clientQuestion = null;
      this.apply(question); // Resume returns to the local question, never to an expired form.
    } else if (event.type === "client_answer" && question.id === event.id) {
      this.clientQuestion = null;
      if (event.decision === "local" || state.steering?.state === "sending" || state.sharing.kind !== "all") {
        this.apply(question);
      } else {
        // Apply the same approval checks and state transition without rendering a second prompt.
        this.state = reduce(state, question);
        // The form showed the whole question, and `routeQuestion` lets none with a picture go there.
        this.answer(event.decision === "allow", true);
      }
      return true;
    } else if (event.type === "stopped" || event.type === "done" || event.type === "failed" ||
               event.type === "step" || event.type === "thinking" || event.type === "guide" || event.type === "undone" ||
               (event.type === "steer" && event.state === "taken")) {
      this.clientQuestion = null;
    }
    return false;
  }

  private answer(allow: boolean, readInClient = false): void {
    const { confirm } = this.state;
    if (confirm === null) return;
    // No allow goes out for a question whose picture is not on screen, whoever asks.
    if (allow && !canAllow(this.state, readInClient)) return;
    // A new instruction is on its way: the question it may withdraw is not allowed meanwhile.
    if (allow && this.state.steering?.state === "sending") return;
    this.sendForTask((task) => ({ type: "answer", task, id: confirm.id, allow }));
    this.apply({ type: "ui/answer", allow, readInClient });
  }

  /** The list moves on here at once. An agent that follows along hears that the step is done, also a step it cannot see. */
  private guideNext(): void {
    const { task } = this.state;
    const id = guideAnswer(this.state);
    this.apply({ type: "ui/guideNext" });
    if (task !== null && id !== null) this.deps.transport.send({ type: "answer", task, id, allow: true });
  }

  /** Runs the task again as it was last asked: with the changes the agent read while it ran. */
  private retry(): void {
    const { fromAgent } = this.state; // pressing Retry does not make another agent's words the person's
    const request = adoptedRequest(this.state);
    this.apply({ type: "ui/dismiss" });
    this.apply({ type: "ui/open" });
    this.submit(request, false, undefined, {}, fromAgent);
  }

  private setPreferences(chosen: Chosen): void {
    this.apply({ type: "ui/setPreferences", chosen });
    // Private mode: the core tells the bridge that runs now itself (`private_mode`); this asks too, when voice shows
    // on. Not always: a line to no bridge would start one.
    if (chosen.sharing.kind !== "all") this.closeVoice("private");
  }

  private runForReal(): void {
    if (!canRunForReal(this.state)) return;
    this.apply({ type: "ui/setMode", mode: "act" });
    this.retry();
  }

  private stopClock(): void {
    if (this.ticker !== null) clearInterval(this.ticker);
    this.ticker = null;
  }

  private tick(): void {
    const now = this.deps.clock();
    if (isRunning(this.state.phase)) this.apply({ type: "ui/tick", at: now });
    else if (this.state.fresh && this.endedAt !== null && now - this.endedAt >= NOTICE_MS) this.apply({ type: "ui/settle" });
  }

  private sendForTask(command: (task: string) => AgentCommand): void {
    if (this.state.task !== null) this.deps.transport.send(command(this.state.task));
  }
}
