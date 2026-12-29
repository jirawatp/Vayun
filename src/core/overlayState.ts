import { isPreviewDataUrl, isScreenText, isTarget, type AgentEvent, type OverlayMode, type SteerState, type VoiceEar, type VoiceProvider, type VoiceState } from "./protocol";
import type { Settings } from "../settings/api";
import { heardWords, inSentenceCase } from "./format";

export type Phase =
  | "idle"
  | "prompt"
  | "thinking"
  | "working"
  | "guiding"
  | "paused"
  | "confirm"
  | "undone"
  | "done"
  | "failed"
  /** Stopped by the person or the core: says so for a few seconds, then the bar goes away. */
  | "stopped";

export interface StepRecord {
  n: number;
  title: string;
  dry: boolean;
}

/**
 * A new instruction typed while the task runs: `sending` until the bridge answers, then as the bridge said (see the
 * `steer` event), or `ended` when the task ended first and the words are given back. `after` is how many steps had
 * come when the agent read it, so it shows in its place among them; `null` until then.
 */
export interface Steering {
  text: string;
  state: "sending" | SteerState | "ended";
  after: number | null;
}

export interface GuideMark {
  n: number;
  total: number;
  title: string;
  shape: string;
  x: number;
  y: number;
  w: number;
  h: number;
  label: string;
  /** Set while the agent follows along: what an answer says the step is done with. Its place is in screen pixels. */
  next?: string;
  acted?: true;
}

/** The pill is one steady line; the panel shows the whole task and takes a follow-up. */
export type View = "pill" | "panel";

/** An earlier request in the same conversation, and how it ended. */
export interface Turn {
  /** The id it ran under. */
  task: string;
  request: string;
  summary: string;
}

/** What the agent may see: every app, the one app Private mode shares, or nothing until one is picked. */
export type Sharing = { kind: "all" } | { kind: "app"; app: string } | { kind: "unpicked" };

/** Which pictures go to a cloud voice with each sentence: the task's window, and the screen while no task runs. */
export interface VoicePictures {
  task: boolean;
  idle: boolean;
}

type VoiceSettings = Partial<Pick<Settings, "voiceApprovals" | "voicePictures">>;

/** What the overlay starts with: the stored settings, or its own defaults in the browser preview, which has none. */
export function preferencesIn(
  settings: (Pick<Settings, "micOn" | "defaultView" | "privateMode" | "privateApp"> & VoiceSettings & Partial<Pick<Settings, "mode">>) | null,
): Preferences {
  if (settings === null) return {};
  const { micOn, mode = "act" } = settings;
  return { micOn, mode, ...chosenIn(settings) };
}

/** The overlay's part of the settings, which can change while it is open. */
export type Chosen = Pick<OverlayState, "defaultView" | "sharing"> & Partial<Pick<OverlayState, "voiceApprovals" | "voicePictures">>;

export function chosenIn(settings: Pick<Settings, "defaultView" | "privateMode" | "privateApp"> & VoiceSettings): Chosen {
  const { defaultView, privateMode, privateApp, voicePictures = {} } = settings;
  const voiceApprovals = settings.voiceApprovals === true;
  if (!privateMode) return { defaultView, sharing: { kind: "all" }, voiceApprovals, voicePictures };
  return {
    defaultView,
    sharing: privateApp === null || privateApp === "" ? { kind: "unpicked" } : { kind: "app", app: privateApp },
    voiceApprovals,
    voicePictures,
  };
}

export const PICK_APP = "Pick the app to share";

/**
 * Where a question's picture is: `none` for a question sent without one; `pending` until the panel has drawn it;
 * `shown` once it has; `missing` when it was sent but may not, or could not, be shown.
 * A question sent with a picture can be allowed only once it is `shown`, and only while the panel shows it:
 * once the panel lets go of it (collapsed, paused) it is `pending` again, to be drawn and seen anew.
 */
export type Picture = "none" | "pending" | "shown" | "missing";

/**
 * Parts to review in the panel before Allow appears. Some questions carry only text.
 */
export type AskPart = "picture" | "question" | "screenText";

/** The largest picture, in pixels each way, the overlay draws; a larger one is `missing`. */
export const PICTURE_MAX_SIDE = 1024;

export interface ConfirmRequest {
  id: string;
  /** The bridge's own words. */
  question: string;
  allow: string;
  /** A picture of what is asked about, shown under the question. Never stored anywhere else. */
  preview: string | null;
  picture: Picture;
  /** Text read from the person's window in the area, one line each. */
  screenText: string[];
  /** What the assistant says it will click, in its own words. */
  target: string | null;
  /** The parts that have been within the panel's visible scroll area while it was open. */
  seen: AskPart[];
  /** The view the person had before this question opened the panel, to go back to once it is answered. */
  returnTo: View | null;
}

/** Local visual prompts can describe a capture or action in more text than the pill can show. */
export const needsPanelReview = (confirm: Pick<ConfirmRequest, "picture" | "id">): boolean =>
  confirm.picture !== "none" ||
  confirm.id.startsWith("native-visual-") ||
  confirm.id.startsWith("native-private-") ||
  confirm.id.startsWith("native-recap-");

/** A prompt sent with a picture must have drawn it, regardless of its id. */
export const readyForReview = (confirm: ConfirmRequest): boolean =>
  confirm.picture === "shown" || (confirm.picture === "none" && needsPanelReview(confirm));

export function partsToSee(confirm: ConfirmRequest): AskPart[] {
  const parts: AskPart[] = confirm.picture === "none" ? ["question"] : ["picture", "question"];
  if (confirm.screenText.length > 0) parts.push("screenText");
  return parts;
}

/**
 * Both the answer button and keyboard shortcut wait for the same review. The form of the MCP client shows a question
 * whole, so a yes there needs none here. No form shows a picture.
 */
export function canAllow(state: OverlayState, readInClient = false): boolean {
  const confirm = state.phase === "confirm" ? state.confirm : null;
  if (confirm === null) return false;
  if (!needsPanelReview(confirm) || (readInClient && confirm.picture === "none")) return true;
  return (
    readyForReview(confirm) && state.view === "panel" && partsToSee(confirm).every((part) => confirm.seen.includes(part))
  );
}

/** What opens inside the panel, under the request box. */
export type Drawer = "voice" | "history";

export interface OverlayState {
  phase: Phase;
  mode: OverlayMode;
  micOn: boolean;
  /**
   * The Settings switch "Approve confirmations by voice": a spoken yes or no through Qwen cloud voice may answer the
   * open question, as its buttons do (`Controller`). On unless the person turned it off.
   */
  voiceApprovals: boolean;
  /** The speaker button: whether Cloud voice may be heard. */
  voiceSound: boolean;
  /** The picture boxes ticked for each provider. */
  voicePictures: Partial<Record<VoiceEar, VoicePictures>>;
  /** Why the last choice about the mode or cloud voice could not be saved; "" when it was. */
  unsaved: string;
  /** The task whose events are accepted. `null` means none is live. */
  task: string | null;
  /** What the person asked for. */
  request: string;
  /** True when the request continues the previous task's conversation. */
  followUp: boolean;
  /** Another agent asked for the task (`run_task` or `drive`): its words stay out of the person's next task. */
  fromAgent: boolean;
  /** The last new instruction typed while this task runs, and those the agent took, in order. */
  steering: Steering | null;
  instructions: Steering[];
  /** What is in the input: typed, heard so far, or given back. */
  draft: string;
  /** The most bytes a request may have here (`tooLong`), or `null` where the agent sets no limit. */
  requestLimit: number | null;
  step: StepRecord | null;
  steps: StepRecord[];
  /** The pointer shown now; `guides` holds the whole sequence. */
  guide: GuideMark | null;
  guides: GuideMark[];
  guideIndex: number;
  confirm: ConfirmRequest | null;
  /** The one line the pill shows for paused, undone, done, failed and stopped. */
  message: string;
  /** True for the first seconds after a task ends: the bar shows how it ended more strongly, then settles. */
  fresh: boolean;
  detail: string;
  startedAt: number | null;
  elapsedMs: number;
  /** Which of the two views is on screen while a task is shown. */
  view: View;
  /** The view a task goes to once it is sent, chosen in settings. */
  defaultView: View;
  /** True while the bar holds the keyboard: the prompt, or a panel opened by the person. */
  focused: boolean;
  /** Cloud voice turned the mic off, not the person: opening the closed bar turns it on again. */
  micTaken: boolean;
  /** The person opened the bar, or clicked its mic, since it last began to take requests: dictation may listen. */
  invited: boolean;
  /** The person typed the draft or was given it back: it outlives a closed bar, and dictation must not replace it. */
  typed: boolean;
  /** The last words dictation put in the draft: they go when the bar closes, also with the microphone off by then. */
  heard: string;
  /** The drawer open in the panel. Never over a question: it would push parts of the question out of the window. */
  drawer: Drawer | null;
  /** Earlier requests in this conversation, oldest first. */
  turns: Turn[];
  /** False while the agent itself waits for the desktop to go idle: only it can end that pause. */
  resumable: boolean;
  /** Where to return to when a pause ends. */
  resumeTo: Phase;
  /** What the agent may see, chosen in settings. */
  sharing: Sharing;
  /** The one app the current task shares, kept as it was when the task was sent. */
  shared: string | null;
  /**
   * The area agreement in force, while the bar lets the agent's clicks through: only the pill shows, and it can
   * be neither clicked nor opened. `null` when none holds.
   */
  hands: string | null;
  /** Shown on the pill when the core could not make the bar clickable again after an agreement. */
  handsNotice: string;
  /** Cloud voice as the bridge last said it is; off until the bridge says on. */
  liveVoice: LiveVoice;
  /** What voice could not pass on, shown on the pill for a few seconds over other voice and task lines; "" when none. */
  voiceAlert: string;
  /** The request said while a task ran, which starts when the task ends by itself; `null` when none waits. */
  voiceNext: { text: string; count: number } | null;
  /** The model this task's run asks, as the bridge said when the run began; `null` until it says. */
  taskModel: TaskModel | null;
}

export interface TaskModel {
  /** The configured provider/model, or the realtime model's name. */
  model: string;
  /** True when it is a realtime model picked in Settings. */
  brain: boolean;
}

/** The words so far while the person speaks, and whether a spoken "continue" would end the pause. */
export interface VoiceActivity {
  state: VoiceState;
  text: string;
  resumes: boolean;
}

export interface LiveVoice {
  provider?: VoiceProvider;
  /** The switch was clicked. The bridge has yet to confirm or refuse the request. */
  opening?: VoiceProvider;
  listening: boolean;
  on: boolean;
  connected: boolean;
  /** What it does now; absent until the bridge says. */
  activity?: VoiceActivity;
  spentUsd: number;
  /** Why it is off when it was not turned off, or the last thing it heard and did. */
  note: string;
}

export const LIVE_VOICE_OFF: LiveVoice = { listening: false, on: false, connected: false, spentUsd: 0, note: "" };

/** What the person chose about cloud voice, which outlives a session, and whether a choice was saved. */
type VoiceChoice =
  | { type: "ui/toggleVoiceSound" }
  | { type: "ui/keepPictures"; provider: VoiceEar; pictures: VoicePictures }
  | { type: "ui/unsaved"; reason: string };

export type UiAction =
  | { type: "ui/open" }
  | { type: "ui/close" }
  | { type: "ui/submit"; task: string; text: string; at: number; fromAgent?: boolean }
  /** A new instruction for the task that runs, typed while it works. */
  | { type: "ui/steer"; text: string }
  | { type: "ui/stop" }
  | { type: "ui/dismiss" }
  | { type: "ui/toggleMic" }
  | VoiceChoice
  | { type: "ui/openingVoice"; provider: VoiceProvider | null }
  /** The voice that started with the bar was given up: it did not connect. */
  | { type: "ui/voiceNotConnected" }
  /** Text put in the input box for the person to run: a spoken task that cloud voice did not run by itself. */
  | { type: "ui/draft"; text: string }
  /** The person changed the words in the box to these. */
  | { type: "ui/typed"; text: string }
  | { type: "ui/setMode"; mode: OverlayMode }
  | { type: "ui/toggleDrawer"; drawer: Drawer }
  /** A past request put in the box as a new one, never as a follow-up of the task on screen. */
  | { type: "ui/reuse"; text: string }
  | { type: "ui/answer"; allow: boolean; readInClient?: boolean }
  /** Voice said yes to a question that must be read first: the panel shows it. */
  | { type: "ui/review" }
  /** The panel drew the question's picture, or could not. */
  | { type: "ui/pictureShown"; id: string }
  | { type: "ui/pictureFailed"; id: string }
  /** A part of the question has been wholly within the panel's visible scroll area. */
  | { type: "ui/partSeen"; id: string; part: AskPart }
  | { type: "ui/guideNext" }
  | { type: "ui/setPreferences"; chosen: Chosen }
  | { type: "ui/tick"; at: number }
  /** The seconds after a task ended are over: the bar settles, and a stopped task's notice goes away. */
  | { type: "ui/settle" }
  /** The voice alert `text` has been shown long enough; a newer one stays. */
  | { type: "ui/voiceAlertExpired"; text: string };

export type OverlayInput = AgentEvent | UiAction;

const RUNNING: readonly Phase[] = ["thinking", "working", "guiding", "paused", "confirm", "undone"];

export const isRunning = (phase: Phase): boolean => RUNNING.includes(phase);

export type Preferences = Partial<Pick<OverlayState, "micOn" | "mode" | "defaultView" | "sharing" | "voiceApprovals" | "voiceSound" | "voicePictures" | "requestLimit">>;

export function initialState(preferences: Preferences = {}): OverlayState {
  const defaultView = preferences.defaultView ?? "pill";
  return {
    phase: "idle",
    mode: "act",
    micOn: false,
    voiceApprovals: false,
    voiceSound: true,
    voicePictures: {},
    unsaved: "",
    task: null,
    request: "",
    followUp: false,
    fromAgent: false,
    steering: null,
    instructions: [],
    draft: "",
    requestLimit: null,
    step: null,
    steps: [],
    guide: null,
    guides: [],
    guideIndex: 0,
    confirm: null,
    message: "",
    fresh: false,
    detail: "",
    startedAt: null,
    elapsedMs: 0,
    resumeTo: "thinking",
    resumable: true,
    sharing: { kind: "all" },
    shared: null,
    hands: null,
    handsNotice: "",
    liveVoice: LIVE_VOICE_OFF,
    voiceAlert: "",
    voiceNext: null,
    taskModel: null,
    ...preferences,
    view: defaultView,
    defaultView,
    focused: false,
    micTaken: false,
    invited: false,
    typed: false,
    heard: "",
    drawer: null,
    turns: [],
  };
}

/** Keeps the settings a person chose; forgets everything about the task. */
const toIdle = (state: OverlayState): OverlayState => ({
  ...initialState({
    mode: state.mode,
    micOn: state.micOn,
    defaultView: state.defaultView,
    sharing: state.sharing,
    voiceApprovals: state.voiceApprovals,
    voiceSound: state.voiceSound,
    voicePictures: state.voicePictures,
    requestLimit: state.requestLimit,
  }),
  micTaken: state.micTaken,
  liveVoice: { ...state.liveVoice, listening: false },
  voiceAlert: state.voiceAlert,
  voiceNext: state.voiceNext,
  ...(state.typed ? { draft: state.draft, typed: true } : {}),
});

/** What the bar says when a task was stopped. */
export const STOPPED = "Stopped";
/** Cloud voice never listens behind a closed bar, so it goes off with the task (`Controller.closeVoice`). */
export const STOPPED_WITH_VOICE = "Stopped. Cloud voice is off";

/**
 * A running task that was stopped says so; anything else just closes. The task itself is over, but the person's own can
 * be followed up as a new task while the notice shows (`open`). Another agent's keeps nothing, whoever stopped it.
 */
const stopped = (state: OverlayState): OverlayState =>
  isRunning(state.phase)
    ? {
        ...toIdle(state), phase: "stopped", message: state.liveVoice.on ? STOPPED_WITH_VOICE : STOPPED, view: "pill", fresh: true,
        turns: state.fromAgent ? [] : [...state.turns, turnOf(state, STOPPED)],
      }
    : toIdle(state);

/** Voice took back a task it had begun itself: the panel stays open and the microphone on, the keyboard where it was. */
const withdrawn = (state: OverlayState): OverlayState =>
  ({ ...toIdle(unsent({ ...state, phase: "prompt" })), liveVoice: state.liveVoice, phase: "prompt", view: "panel", focused: state.focused });

const endedUnfinished = (state: OverlayState, event: Extract<AgentEvent, { type: "stopped" }>): OverlayState =>
  event.withdrawn ? withdrawn(state) : stopped(state);

/** Where a request can be typed: the prompt, or under the answer of a finished task. */
const TAKES_REQUEST: readonly Phase[] = ["prompt", "done", "failed"];
export const takesRequest = (phase: Phase): boolean => TAKES_REQUEST.includes(phase);

/** Whether a click on the mic, or its key, starts dictation: the mic is on, but a task ended since the last opening. */
export const awaitsInvite = (state: OverlayState): boolean => takesRequest(state.phase) && state.micOn && !state.invited;

/** GPT-Live is conversation only. Stop local task dictation as soon as the user requests it. */
export const blocksDictation = (voice: LiveVoice): boolean => voice.on || voice.opening === "gpt-live";

/** Whether dictated words are taken. Never because a task ended: talk in the room would then start another. */
export const takesDictation = (state: OverlayState): boolean =>
  takesRequest(state.phase) && state.micOn && state.invited && !state.typed && !blocksDictation(state.liveVoice);

/** Words that went out leave the input; others the person typed stay in it. */
const sentDraft = (state: OverlayState, text: string): Pick<OverlayState, "draft" | "typed"> =>
  state.typed && state.draft.trim() !== text ? { draft: state.draft, typed: true } : { draft: "", typed: false };

/** Words as the input gives them back: it ends every line with \n. */
const boxed = (text: string): string => text.replace(/\r\n?/g, "\n");

/** Puts words back in the input, after any typed since. */
const giveBack = (state: OverlayState, text: string): Pick<OverlayState, "draft" | "typed"> =>
  ({ draft: boxed(state.draft === "" ? text : `${state.draft} ${text}`), typed: true });

function submit(state: OverlayState, action: Extract<UiAction, { type: "ui/submit" }>): OverlayState {
  const text = action.text.trim();
  if (!takesRequest(state.phase) || text === "") return state;
  const { sharing } = state;
  if (sharing.kind === "unpicked") {
    const detail = "Private mode is on. Choose the app in Settings → Privacy and safety.";
    return { ...toIdle(state), phase: "failed", request: text, message: PICK_APP, detail };
  }
  // After a stop the task is gone but its turns are kept: the follow-up runs as a new task, so nothing the stopped one
  // still says can reach it.
  const turns = state.task === null ? state.turns : [...state.turns, turnOf(state, state.message)];
  return {
    ...toIdle(state),
    // The microphone session survives a typed task and follow-ups. Its first frame is reported only once.
    liveVoice: state.liveVoice,
    ...sentDraft(state, text),
    phase: "thinking",
    task: state.task ?? action.task,
    request: text,
    followUp: turns.length > 0,
    fromAgent: action.fromAgent === true || state.fromAgent,
    turns,
    startedAt: action.at,
    shared: sharing.kind === "app" ? sharing.app : null,
  };
}

/** A guide the agent has finished explaining, its pointers still on screen while the person goes through them. */
const guideFinished = (state: OverlayState): boolean => state.phase === "guiding" && state.message !== "";

/**
 * Whether a new instruction can be typed now: the agent still works on the task and the bar is not letting clicks
 * through. Not for a guide the agent has finished: nothing would read it.
 */
export const takesSteering = (state: OverlayState): boolean =>
  isRunning(state.phase) && state.hands === null && !guideFinished(state);

/**
 * What the task was asked, with the changes the agent read while it ran: what a retry runs, what a follow-up
 * recalls and what the history keeps. A change it never read is not in it (it was given back).
 */
export function adoptedRequest(state: OverlayState): string {
  const read = state.instructions.filter((given) => given.state === "read").map((given) => given.text);
  return [state.request, ...read.map((text) => `Changed while it ran: ${text}`)].join("\n\n");
}

/** The task shown, as the next request tells of it. */
const turnOf = (state: OverlayState, summary: string): Turn =>
  ({ task: state.task ?? "", request: adoptedRequest(state), summary });

/** A finished dry run of a request that makes sense alone; one that follows up on others would lose what it is about. */
export const canRunForReal = (state: OverlayState): boolean =>
  state.phase === "done" && state.turns.length === 0 && state.steps.some((step) => step.dry);

function steer(state: OverlayState, typed: string): OverlayState {
  const text = typed.trim();
  // One at a time: the next waits until the bridge has answered for this one.
  if (!takesSteering(state) || text === "" || state.steering?.state === "sending") return state;
  return { ...state, ...sentDraft(state, text), steering: { text, state: "sending", after: null } };
}

/**
 * The bridge's answer to a new instruction. Once taken, a question that was open is gone: the bridge answered it no
 * for the agent to plan again, so its Allow can no longer be pressed. A pause stays as it was.
 */
function steered(state: OverlayState, said: SteerState, whole = false): OverlayState {
  const { steering } = state;
  if (said === "read") {
    // The agent reads every instruction it has taken at once, before its next step.
    if (!state.instructions.some((given) => given.after === null)) return state;
    const after = state.steps.length;
    const instructions = state.instructions.map((given) => (given.after === null ? { ...given, state: said, after } : given));
    const last = steering?.state === "taken" ? { ...steering, state: said, after } : steering;
    return { ...state, steering: last, instructions };
  }
  if (steering === null || steering.state !== "sending") return state;
  // The questions that follow are about the whole sentence, so it takes the place of its first words.
  if (whole && said === "taken") return { ...state, request: steering.text, steering: null };
  const answered = { ...steering, state: said };
  if (said === "not_taken") return { ...state, ...giveBack(state, answered.text), steering: answered };
  const next = { ...state, steering: answered, instructions: [...state.instructions, answered] };
  if (state.phase === "confirm") return { ...next, phase: "thinking" };
  // The pointers were for the old instruction: they go, and the agent's new ones take their place.
  if (state.phase === "guiding") return { ...next, phase: "thinking", guide: null, guides: [], guideIndex: 0 };
  if (state.phase === "paused" && state.resumeTo === "confirm") return { ...next, resumeTo: "thinking" };
  if (state.phase === "paused" && state.resumeTo === "guiding") {
    return { ...next, resumeTo: "thinking", guide: null, guides: [], guideIndex: 0 };
  }
  return next;
}

/**
 * The task ended before new words reached the agent: before the bridge answered for them, or taken but never read.
 * They are given back, to send as a follow-up, and are not among the changes the task was run with.
 */
function unsent(state: OverlayState): OverlayState {
  if (isRunning(state.phase)) return state;
  const unread = state.instructions.filter((given) => given.after === null);
  const sending = state.steering?.state === "sending" ? [state.steering] : [];
  const back = [...unread, ...sending].map((given) => given.text).join(" ");
  if (back === "") return state;
  const instructions = state.instructions.filter((given) => given.after !== null);
  return { ...state, ...giveBack(state, back), instructions, steering: { text: back, state: "ended", after: null } };
}

/** True once no more pointers can come: the known total is shown, or the agent has finished. */
export function guideComplete(state: OverlayState): boolean {
  const total = state.guide?.total ?? 0;
  if (total > 0) return state.guides.length >= total;
  return state.message !== "";
}

function nextGuide(state: OverlayState): OverlayState {
  if (state.phase !== "guiding") return state;
  const guideIndex = state.guideIndex + 1;
  const guide = state.guides[guideIndex];
  if (guide !== undefined) return { ...state, guideIndex, guide };
  if (!guideComplete(state)) return state;
  return { ...state, phase: "done", fresh: true, guide: null, guides: [], guideIndex: 0, message: state.message || "Guide finished" };
}

function addGuide(state: OverlayState, mark: GuideMark): OverlayState {
  if (mark.next !== undefined && state.guides.some((shown) => shown.n === mark.n)) return followGuide(state, mark);
  const guides = [...state.guides, mark];
  // The agent names one step at a time: this one follows the step that the person did.
  const guideIndex = state.guides[state.guideIndex]?.acted === true ? state.guideIndex + 1 : state.guideIndex;
  return { ...state, phase: "guiding", guides, guideIndex, guide: guides[guideIndex] ?? mark };
}

/**
 * The agent follows along: the mark takes the place of the one its step had, so an old circle goes, and the list goes
 * on when the person did the step. It never goes back to a step the person has left.
 */
function followGuide(state: OverlayState, mark: GuideMark): OverlayState {
  // After a change of the task the first step here is not number one.
  const at = state.guides.findIndex((shown) => shown.n === mark.n);
  const guides = state.guides.map((shown, index) => (index === at ? mark : shown));
  const guideIndex = mark.acted === true ? Math.max(state.guideIndex, at) : state.guideIndex;
  // A hold keeps the screen as it is until "resumed".
  const phase = state.phase === "paused" ? state.phase : "guiding";
  const next = { ...state, phase, guides, guideIndex, guide: guides[guideIndex] ?? mark } satisfies OverlayState;
  return mark.acted === true && guideIndex === at ? nextGuide(next) : next;
}

/** The id that tells the agent the person is done with the step on screen; none once it has stopped following along. */
export function guideAnswer(state: OverlayState): string | null {
  return state.phase === "guiding" && state.message === "" ? state.guide?.next ?? null : null;
}

function finish(state: OverlayState, summary: string): OverlayState {
  // A step the person has yet to do stays on screen.
  if (state.phase === "guiding" && state.guide?.acted !== true) return { ...state, message: summary };
  return { ...state, phase: "done", fresh: true, message: summary, detail: "", guide: null, confirm: null };
}

function reuse(state: OverlayState, text: string): OverlayState {
  if (isRunning(state.phase)) return state;
  // The microphone is off: a sentence heard would replace the request and run.
  const box = { draft: boxed(text), typed: true };
  return { ...toIdle(state), ...box, liveVoice: state.liveVoice, micOn: false, micTaken: false, phase: "prompt", view: "panel", focused: true };
}

function open(state: OverlayState): OverlayState {
  // While the bar lets clicks through, nothing the person could not click may open over the area.
  if (state.hands !== null) return state;
  const opened = { view: "panel", focused: true, invited: true } as const;
  const mic = { micOn: state.micOn || state.micTaken, micTaken: false };
  if (state.phase === "idle") {
    const { liveVoice } = state;
    const note = liveVoice.note === VOICE_NOT_CONNECTED ? "" : liveVoice.note;
    return { ...state, ...opened, ...mic, phase: "prompt", liveVoice: { ...liveVoice, note } };
  }
  // A stopped task is over, but what the person said stays: the next request follows it up. Closing the prompt forgets it.
  if (state.phase === "stopped") return { ...toIdle(state), ...opened, ...mic, phase: "prompt", turns: state.turns };
  // Opened while the task runs, it is to watch or steer: dictation waits for an opening after the end.
  return { ...state, ...opened, invited: takesRequest(state.phase) };
}

function close(state: OverlayState): OverlayState {
  if (state.phase === "prompt") return toIdle(state);
  if (state.phase === "idle" || (state.view === "pill" && !state.focused)) return state;
  // Words heard so far go, as in a closed prompt.
  const draft = !state.typed && state.draft === state.heard ? "" : state.draft;
  return { ...keepChosenView(state), view: "pill", focused: false, invited: false, draft };
}

function settled(state: OverlayState): OverlayState {
  if (state.phase === "stopped") return toIdle(state);
  return state.fresh ? { ...state, fresh: false } : state;
}

const openingVoice = (state: OverlayState, opening: VoiceProvider | null): OverlayState =>
  ({ ...state, liveVoice: opening ? { ...LIVE_VOICE_OFF, opening } : LIVE_VOICE_OFF, voiceNext: null });

function reduceVoiceChoice(state: OverlayState, action: VoiceChoice): OverlayState {
  switch (action.type) {
    case "ui/toggleVoiceSound":
      return { ...state, voiceSound: !state.voiceSound };
    case "ui/keepPictures":
      return { ...state, voicePictures: { ...state.voicePictures, [action.provider]: action.pictures } };
    case "ui/unsaved":
      return { ...state, unsaved: action.reason };
  }
}

function reduceUi(state: OverlayState, action: UiAction): OverlayState {
  switch (action.type) {
    case "ui/open":
      return open(state);
    case "ui/close":
      return close(state);
    case "ui/setPreferences":
      // Cloud voice stays as the bridge says it is: the controller asks it off for Private mode, and the line and badge
      // go off when the bridge says it is off, never before.
      return { ...state, ...action.chosen, liveVoice: action.chosen.sharing.kind === "all" ? state.liveVoice :
        { ...state.liveVoice, listening: false, note: "" } };
    case "ui/draft":
      // The prompt, or a finished task's box, where words run as its follow-up.
      return takesRequest(state.phase) ? { ...state, draft: boxed(action.text), typed: false } : state;
    case "ui/typed":
      return { ...state, draft: action.text, typed: action.text.trim() !== "" };
    case "ui/submit":
      return submit(state, action);
    case "ui/steer":
      return steer(state, action.text);
    case "ui/stop":
      return stopped(state);
    case "ui/dismiss":
      return toIdle(state);
    case "ui/settle":
      return settled(state);
    case "ui/toggleMic":
      // Turned on where a request is taken, the click is also the wish to talk.
      return { ...state, micOn: !state.micOn, micTaken: false, invited: takesRequest(state.phase) && state.view === "panel" };
    case "ui/openingVoice":
      return openingVoice(state, action.provider);
    case "ui/voiceNotConnected":
      return { ...state, liveVoice: { ...LIVE_VOICE_OFF, note: VOICE_NOT_CONNECTED } };
    case "ui/setMode":
      return isRunning(state.phase) ? state : { ...state, mode: action.mode };
    case "ui/toggleDrawer":
      return { ...state, drawer: state.drawer === action.drawer ? null : action.drawer };
    case "ui/reuse":
      return reuse(state, action.text);
    case "ui/answer":
      if (state.phase !== "confirm" || (action.allow && !canAllow(state, action.readInClient))) return state;
      return { ...state, phase: "thinking", confirm: null, view: state.confirm?.returnTo ?? state.view };
    case "ui/review":
      return review(state);
    case "ui/pictureShown":
    case "ui/pictureFailed":
      return pictureDrawn(state, action.id, action.type === "ui/pictureShown" ? "shown" : "missing");
    case "ui/partSeen":
      return partSeen(state, action.id, action.part);
    case "ui/guideNext":
      return nextGuide(state);
    case "ui/voiceAlertExpired":
      return state.voiceAlert === action.text && action.text !== "" ? { ...state, voiceAlert: "" } : state;
    case "ui/tick":
      return isRunning(state.phase) && state.startedAt !== null
        ? { ...state, elapsedMs: Math.max(0, action.at - state.startedAt) }
        : state;
    default:
      return reduceVoiceChoice(state, action);
  }
}

/** The person collapsed the panel a question opened: from then on the view is theirs, kept once it is answered. */
const keepChosenView = (state: OverlayState): OverlayState =>
  state.confirm?.returnTo == null ? state : { ...state, confirm: { ...state.confirm, returnTo: null } };

/**
 * Shows the open question in the panel. The keyboard stays where it is, unlike `open`: the person may be typing in
 * another app, where a key meant for it would then answer. Nothing counts as seen before the panel has shown it.
 */
function review(state: OverlayState): OverlayState {
  if (state.phase !== "confirm" || state.confirm === null || state.view === "panel") return state;
  return { ...state, view: "panel", confirm: { ...state.confirm, returnTo: state.view } };
}

/** True while the panel is on screen with the open question in it, so its picture can be in the page. */
const panelShowsQuestion = (state: OverlayState): boolean => state.phase === "confirm" && state.view === "panel";

/** Once missing, a picture stays missing: only a new question can bring the allow button back. */
function pictureDrawn(state: OverlayState, id: string, picture: "shown" | "missing"): OverlayState {
  const { confirm } = state;
  if (confirm === null || confirm.id !== id || confirm.picture === "none" || confirm.picture === "missing") return state;
  if (!panelShowsQuestion(state) || confirm.picture === picture) return state;
  return { ...state, confirm: { ...confirm, picture } };
}

/** Count only parts of the question currently displayed in the panel. */
function partSeen(state: OverlayState, id: string, part: AskPart): OverlayState {
  const { confirm } = state;
  if (confirm === null || confirm.id !== id || !readyForReview(confirm) || !panelShowsQuestion(state)) return state;
  if (confirm.seen.includes(part) || !partsToSee(confirm).includes(part)) return state;
  return { ...state, confirm: { ...confirm, seen: [...confirm.seen, part] } };
}

/**
 * A picture the panel no longer shows (collapsed to the pill, or the question paused) is let go of by the view:
 * it goes back to `pending` and nothing of it counts as seen until it is drawn and seen again.
 */
function letGoOfPicture(state: OverlayState): OverlayState {
  const { confirm } = state;
  if (confirm === null || panelShowsQuestion(state)) return state;
  if (confirm.picture !== "shown" && confirm.seen.length === 0) return state;
  return { ...state, confirm: { ...confirm, picture: confirm.picture === "shown" ? "pending" : confirm.picture, seen: [] } };
}

function confirmOf(event: Extract<AgentEvent, { type: "confirm" }>): Omit<ConfirmRequest, "returnTo"> {
  // Text sent but past its limits makes the question one whose parts cannot all be shown: never "no text".
  const broken =
    (event.screen_text !== undefined && !isScreenText(event.screen_text)) || (event.target !== undefined && !isTarget(event.target));
  const sent = event.preview !== undefined || broken;
  const preview = sent && !broken && isPreviewDataUrl(event.preview) ? event.preview : null;
  const picture = !sent ? "none" : preview === null ? "missing" : "pending";
  return {
    id: event.id,
    question: event.called === undefined ? event.question : `${event.question} ${event.called}`,
    allow: event.allow,
    preview,
    picture,
    screenText: isScreenText(event.screen_text) ? [...event.screen_text] : [],
    target: isTarget(event.target) ? event.target : null,
    seen: [],
  };
}

function reduceHeard(state: OverlayState, event: Extract<AgentEvent, { type: "heard" }>): OverlayState {
  return takesDictation(state) ? { ...state, draft: event.text, heard: event.text } : state;
}

function reduceTaskEvent(
  state: OverlayState,
  event: Exclude<AgentEvent, { type: "heard" | "hands" | "live_voice" | "voice_intent" | "voice_request" | "voice_steer" | "voice_answer" | "voice_cut" | "voice_ready" | "voice_listening" | "voice_activity" | "voice_audio" | "voice_queue" | "voice_alert" }>,
): OverlayState {
  if (event.task !== state.task || !isRunning(state.phase)) return state;
  switch (event.type) {
    case "client_answer":
      return state; // The controller matches a reply to a pending client form.
    // Once a guide is on screen it stays there while the agent goes on looking and thinking.
    // A hold ("Holding…" while the user speaks, or a pause) stays on screen until "resumed": the model call or step
    // under way when it began may still finish, and comes back after it (v7, 2026-12-21: the text was gone at once).
    case "thinking":
      if (state.phase === "paused") return state.resumeTo === "guiding" ? state : { ...state, resumeTo: "thinking" };
      return state.phase === "guiding" ? state : { ...state, phase: "thinking" };
    case "step": {
      const step = { n: event.n, title: event.title, dry: event.dry };
      if (state.phase === "paused") {
        const resumeTo = state.resumeTo === "guiding" ? "guiding" : "working";
        return { ...state, resumeTo, step, steps: [...state.steps, step] };
      }
      const phase = state.phase === "guiding" ? "guiding" : "working";
      return { ...state, phase, step, steps: [...state.steps, step] };
    }
    case "guide": {
      const { type: _type, task: _task, ...mark } = event;
      return addGuide(state, mark);
    }
    case "confirm": {
      const asked = confirmOf(event);
      const review = needsPanelReview(asked);
      // A question that follows one that opened the panel goes back to the same view.
      const returnTo = !review ? null : state.view === "panel" ? state.confirm?.returnTo ?? null : state.view;
      return { ...state, phase: "confirm", confirm: { ...asked, returnTo }, view: review ? "panel" : state.view };
    }
    case "paused":
      return {
        ...state,
        phase: "paused",
        message: event.reason,
        resumable: event.resumable,
        resumeTo: state.phase === "paused" ? state.resumeTo : state.phase,
      };
    case "resumed":
      return state.phase === "paused" ? { ...state, phase: state.resumeTo, message: "" } : state;
    case "keys":
    case "pointer":
      return state;
    case "steer":
      return steered(state, event.state, event.whole);
    case "task_model":
      return { ...state, taskModel: { model: event.model, brain: event.brain } };
    case "undone":
      return { ...state, phase: "undone", message: event.summary };
    case "done":
      return unsent(finish(state, event.summary));
    case "failed":
      return unsent({ ...state, phase: "failed", fresh: true, message: event.reason, detail: event.detail, guide: null, confirm: null });
    case "stopped":
      return endedUnfinished(state, event);
  }
}

const isUiAction = (input: OverlayInput): input is UiAction => input.type.startsWith("ui/");

/** Text on the pill while the bar lets the agent's clicks through. */
export const HANDS_BUSY = "Clicking in the area: press Esc to stop (moving the mouse also stops it)";

/** Events of the task that end the agreement; the core puts the bar back before they come, and so does this. */
const ENDS_HANDS: readonly AgentEvent["type"][] = ["confirm", "failed", "done", "stopped", "paused"];

/** True while the open question is shown, or paused on. */
const asking = (state: OverlayState): boolean =>
  state.phase === "confirm" || (state.phase === "paused" && state.resumeTo === "confirm");

function reduceHands(state: OverlayState, event: Extract<AgentEvent, { type: "hands" }>): OverlayState {
  const noticed = event.notice === undefined ? state : { ...state, handsNotice: event.notice };
  if (event.state === "free") return noticed.hands === event.agreement ? { ...noticed, hands: null } : noticed;
  // Never over a question: its buttons could not be clicked.
  if (event.task !== state.task || !isRunning(state.phase) || asking(state)) return noticed;
  return { ...keepChosenView(noticed), hands: event.agreement, view: "pill", focused: false };
}

/** A drawer shows only in the panel, and gives way to a question. */
function closeDrawer(state: OverlayState): OverlayState {
  const panel = state.phase === "prompt" || (state.phase !== "idle" && state.view === "panel");
  return state.drawer === null || (panel && state.phase !== "confirm") ? state : { ...state, drawer: null };
}

/** What must hold after every change of phase or view. */
const settle = (state: OverlayState): OverlayState => closeDrawer(letGoOfPicture(state));

function reduceListening(state: OverlayState): OverlayState {
  if (!state.liveVoice.on || state.sharing.kind !== "all" || state.phase === "idle") return state;
  return { ...state, liveVoice: { ...state.liveVoice, listening: true, note: "" } };
}

function reduceActivity(state: OverlayState, { state: now, text, resumes }: Extract<AgentEvent, { type: "voice_activity" }>): OverlayState {
  return state.liveVoice.on ? { ...state, liveVoice: { ...state.liveVoice, activity: { state: now, text, resumes } } } : state;
}

/** The whole behaviour of the overlay: what it shows after each thing that happens. */
export function reduce(state: OverlayState, input: OverlayInput): OverlayState {
  if (isUiAction(input)) return settle(reduceUi(state, input));
  if (input.type === "live_voice") return reduceLiveVoice(state, input);
  if (input.type === "voice_queue") {
    const voiceNext = input.count > 0 && input.text !== "" ? { text: input.text, count: input.count } : null;
    return state.liveVoice.on ? { ...state, voiceNext } : state;
  }
  if (input.type === "voice_alert") return state.liveVoice.on && input.text !== "" ? { ...state, voiceAlert: input.text } : state;
  if (input.type === "voice_intent") return { ...state, liveVoice: { ...state.liveVoice, note: intentNote(input) } };
  if (input.type === "voice_listening") return reduceListening(state);
  if (input.type === "voice_activity") return reduceActivity(state, input);
  if (input.type === "voice_ready" || input.type === "voice_audio" || input.type === "voice_cut") return state; // consumed by native audio
  // The controller sends them, as typed text or as the question's buttons would.
  if (input.type === "voice_request" || input.type === "voice_steer" || input.type === "voice_answer") return state;
  if (input.type === "heard") return reduceHeard(state, input);
  if (input.type === "hands") return settle(reduceHands(state, input));
  // The bar takes clicks again before a question or an ending is shown.
  const ready = ENDS_HANDS.includes(input.type) && input.task === state.task && state.hands !== null ? { ...state, hands: null } : state;
  return settle(closeStaleConfirm(ready.confirm, reduceTaskEvent(ready, input)));
}

/**
 * A question is open only while it is asked, or paused on; once the task moves on, it and its picture go, and the
 * view it opened goes back to the one the person had.
 */
function closeStaleConfirm(before: ConfirmRequest | null, state: OverlayState): OverlayState {
  if (state.phase === "confirm" || (state.phase === "paused" && state.resumeTo === "confirm")) return state;
  const returnTo = before?.returnTo ?? null;
  const view = returnTo !== null && state.phase !== "idle" ? returnTo : state.view;
  if (state.confirm === null && view === state.view) return state;
  return { ...state, confirm: null, view };
}

// What the app says when the agent goes away with voice on: VOICE_LOST in src-tauri/src/agent.rs, word for word.
const VOICE_LOST = "Voice stopped with the agent. Turn Cloud voice on again.";
/** What the bar says when the voice that started with it did not connect. */
const VOICE_NOT_CONNECTED = "Cloud voice could not connect, so it is off.";

/** The bridge started after voice was lost says "off" without a reason: the loss stays readable. */
function voiceNote(before: LiveVoice, event: Extract<AgentEvent, { type: "live_voice" }>): string {
  return !event.on && !event.reason && [VOICE_LOST, VOICE_NOT_CONNECTED].includes(before.note) ? before.note : event.reason;
}

/** What voice was doing stays while it is on; the next session starts without it. */
const keptActivity = (on: boolean, { activity }: LiveVoice): Pick<LiveVoice, "activity"> => (on && activity ? { activity } : {});

const withMicTaken = (state: OverlayState): OverlayState => ({ ...state, micOn: false, micTaken: state.micTaken || state.micOn });

function reduceLiveVoice(state: OverlayState, event: Extract<AgentEvent, { type: "live_voice" }>): OverlayState {
  // What the bridge says, even in Private mode: a line that says on while Private is chosen must show it is on.
  const { on } = event;
  // A cold bridge announces "off" before it processes the queued request. It can still be cancelled.
  const { opening } = state.liveVoice;
  if (opening && !on && !event.reason) return state;
  const provider = event.voice_provider ?? opening ?? (on && state.liveVoice.on ? state.liveVoice.provider : undefined);
  const liveVoice = {
    ...(provider ? { provider } : {}), ...keptActivity(on, state.liveVoice), on, listening: on && state.liveVoice.listening,
    connected: on && event.connected, spentUsd: event.spent_usd, note: voiceNote(state.liveVoice, event),
  };
  return { ...(on ? withMicTaken(state) : state), liveVoice, voiceNext: on ? state.voiceNext : null };
}

/** What was heard and done, as the bar shows it: the user's words, then what voice did with them. */
function intentNote(event: Extract<AgentEvent, { type: "voice_intent" }>): string {
  const heard = event.heard === "" ? "" : `Heard "${heardWords(event.heard)}": `;
  if (event.intent === "cancel_next") return `${heard}next request cancelled`;
  const what =
    event.intent === "answer" && event.done ? event.note || event.intent : event.text === "" ? event.intent : `${event.intent} "${inSentenceCase(event.text)}"`;
  return `${heard}${what}${event.done ? "" : ` (not done: ${event.note})`}`;
}
