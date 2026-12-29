// Starts the view this window was opened for. Wiring only: each part is tested on its own.
import { chosenIn, initialState, preferencesIn, type OverlayState } from "./core/overlayState";
import { isNative } from "./core/native";
import type { RemoteRequest } from "./core/remoteRouter";
import { REQUEST_LIMIT } from "./core/requestLimit";
import { routeShortcut } from "./core/shortcutRouter";
import type { OverlayMode, VoiceProvider } from "./core/protocol";
import type { Platform } from "./core/shortcuts";
import type { HistoryItem, Settings } from "./settings/api";
import { fakeHistory } from "./transport/fakeHistory";
import { FakeTransport } from "./transport/fakeTransport";
import { tauriVoiceKeeper, tauriVoiceSetup } from "./transport/tauriVoiceSetup";
import { inTauri, listenJson, tauriShell } from "./transport/tauriShell";
import { TauriTransport } from "./transport/tauriTransport";
import { Controller, type ControllerDeps, type VoiceKeeper } from "./ui/controller";
import { createInkView } from "./ui/inkView";
import { createMascotView } from "./ui/mascotView";
import { createWelcomeView, type Permissions, type StreamingApi } from "./welcome/welcomeView";
import type { KeyStatus } from "./settings/api";
import { attachBarDrag } from "./ui/barDrag";
import { createBarSizer } from "./ui/barSizer";
import { createShellSync, type ForwardedState } from "./ui/shellSync";
import { PanelKeys, previewShortcuts, shellShortcuts, type ShortcutSource } from "./ui/panelKeys";
import { demoAllows, isPortableBar } from "./ui/portableBar";
import { createView, type Emit } from "./ui/view";
import { speechLocale, speechSourceFor, VoiceLink, WebSpeechSource } from "./ui/voice";
import type { VoiceSetupApi } from "./ui/voiceChecklist";
import { loadVoiceSound, saveVoiceSound } from "./ui/voiceSound";

const params = new URLSearchParams(location.search);
const root = document.getElementById("root") as HTMLElement;
document.documentElement.dataset["view"] = params.get("view") ?? "bar";
document.documentElement.dataset["shell"] = inTauri() ? "tauri" : "browser";

let taskCount = 0;
const newTaskId = (): string => `task-${Date.now().toString(36)}-${++taskCount}`;

const shortcutSource = (): Promise<ShortcutSource> =>
  inTauri() ? shellShortcuts(tauriShell) : Promise.resolve(previewShortcuts());

const readHistory = async (): Promise<HistoryItem[]> =>
  inTauri() ? ((await tauriShell.invoke("list_history")) as HistoryItem[]) : fakeHistory(Date.now());

/** Cloud voice has no audio device on Linux yet (until it is checked on real hardware), nor in the browser preview. */
const voiceSetupOn = (platform: string): VoiceSetupApi | null =>
  ["", "linux"].includes(platform) ? null : { ...tauriVoiceSetup, windows: platform === "windows" };

const voiceOnOpen = async (platform: string): Promise<VoiceProvider | null> =>
  voiceSetupOn(platform) === null ? null : ((await tauriShell.invoke("voice_on_open")) as VoiceProvider | null);

/** Saves cloud voice as it is left, where it can be set up. */
const voiceKeeperOn = (platform: string): VoiceKeeper | undefined => (voiceSetupOn(platform) === null ? undefined : tauriVoiceKeeper);

const keepMode = async (mode: OverlayMode): Promise<void> => void (await tauriShell.invoke("keep_mode", { mode }));
const modeKeeperOn = (tauri: boolean): typeof keepMode | undefined => (tauri ? keepMode : undefined);

async function startBar(): Promise<void> {
  const tauri = inTauri();
  const [settings, shortcuts] = await Promise.all([
    tauri ? tauriShell.invoke("get_settings") as Promise<Settings> : null,
    shortcutSource(),
  ]);
  const portable = isPortableBar(params, settings);
  const transport = tauri && (portable || params.get("fake") !== "1") ? new TauriTransport(tauriShell) : new FakeTransport();
  let appearance = settings?.appearance ?? "pill";
  // The popover hangs from the tray icon; a bar at the top can be dragged.
  const movable = (): boolean => appearance !== "popover";
  const markMovable = (): void => void (document.documentElement.dataset["movable"] = String(movable()));
  markMovable();
  const keys = await PanelKeys.load(shortcuts, settings?.showShortcutHints);
  const sync = tauri ? createShellSync(tauriShell) : () => {};
  let controller: Controller | null = null;
  const dispatch: Emit = (intent) => {
    if (controller && (!portable || demoAllows(intent, controller.current.phase))) controller.handle(intent);
  };
  const platform = tauri ? shortcuts.platform : "";
  document.documentElement.dataset["platform"] = platform;
  // "My language" in Settings, read again when Settings change: listening starts in the language picked then.
  let language = settings?.language;
  const locale = (): string => speechLocale(language, navigator.language);
  // Windows dictation can use the WebView microphone even without native voice support.
  const speech = portable ? null : await speechSourceFor(platform, tauri ? tauriShell : null, locale);
  let voice: VoiceLink | null = null;
  const show = createView(
    root,
    dispatch,
    () => keys.labels(),
    speech === null ? false : {
      get available() {
        return speech.available;
      },
      name: speech.name,
      get reason() {
        return speech.reason ?? null;
      },
      get stopped() {
        return speech.stopped ?? null;
      },
      get held() {
        return voice?.held ?? null;
      },
      onDevice: speech.onDevice,
      setup: voiceSetupOn(platform),
    },
    readHistory,
    undefined,
    portable,
  );
  const redraw = (): void => {
    if (controller !== null) show(controller.current);
  };
  if (speech !== null) voice = new VoiceLink(speech, {
    heard: (text) => controller?.hear(text),
    submit: (text) => controller?.handle({ type: "submit", text }),
    held: redraw,
    ended: redraw,
  });
  const render = (state: OverlayState): void => {
    // First, so the panel says what dictation does now.
    voice?.update(state);
    show(state);
    sync(state);
  };
  const services: Omit<ControllerDeps, "transport" | "render" | "clock" | "newTaskId"> = portable ? {
    openPane: () => {},
    preferences: { defaultView: settings?.defaultView ?? "pill" },
  } : {
    openPane: (pane) => void tauriShell.invoke("open_settings", { pane }),
    declineRemote: (request) => void tauriShell.invoke("remote_declined", { request }),
    voiceOnOpen: () => voiceOnOpen(platform),
    keepVoice: voiceKeeperOn(platform),
    preferences: { ...preferencesIn(settings), voiceSound: loadVoiceSound(localStorage), requestLimit: isNative(params) ? REQUEST_LIMIT : null },
    keepMode: modeKeeperOn(tauri),
    saveVoiceSound: (on) => saveVoiceSound(localStorage, on),
  };
  controller = new Controller({ transport, render, clock: () => Date.now(), newTaskId, ...services });
  const active = controller;
  if (tauri && speech !== null) {
    listenJson<Settings>("settings-changed", (next) => {
      appearance = next.appearance;
      if (next.language !== language) {
        language = next.language;
        // Listening may work in one language and not in another: the mic's state is asked again.
        void (speech.refresh?.() ?? Promise.resolve()).then(() => {
          voice?.relisten(active.current);
          redraw();
        });
      }
      markMovable();
      active.handle({ type: "setPreferences", chosen: chosenIn(next) });
      void keys.reload(next.showShortcutHints).then(() => show(active.current));
    });
  }
  // Panel keys reach this window only while it has the keyboard; the global ones come as "shortcut" events.
  const keyTarget = portable ? {
    get current() { return active.current; },
    accepts: (intent: Parameters<Emit>[0]) => demoAllows(intent, active.current.phase),
    handle: dispatch,
  } : active;
  window.addEventListener("keydown", (event) => keys.press(event, keyTarget));

  if (tauri) {
    const onShortcut = (action: string): void => {
      const intent = routeShortcut(action, active.current);
      // A click in the mascot window may have taken focus from an already-open panel.
      if (action === "review" && intent?.type === "open" && active.current.focused) void tauriShell.invoke("take_focus");
      if (intent !== null) dispatch(intent);
    };
    if (portable) {
      // Wait for the shortcut listener before the demo can open the bar. No remote inbox.
      void listenJson<string>("shortcut", onShortcut)
        .then(() => tauriShell.invoke("bar_listening"))
        .catch(() => console.error("Vayun could not start the offline demo bar."));
    } else {
      // Other agents' requests wait in the app until this listens (a bar never shown may not have run yet, on Linux).
      void listenJson<RemoteRequest>("remote", (request) => active.handleRemote(request))
        .then(() => tauriShell.invoke("bar_listening"))
        // Held requests then stay in the app and are never sent (none older than 5 s is): their clients stop waiting
        // on their own, and nothing starts late.
        .catch(() => console.error("Vayun could not listen for other agents."));
      tauriShell.listen("shortcut", onShortcut);
    }
    attachBarDrag(root, tauriShell, movable, (run) => requestAnimationFrame(run));
    // A long answer may use most of the screen before the panel scrolls.
    const bodyMax = Math.max(320, Math.round(screen.availHeight - 300));
    document.documentElement.style.setProperty("--body-max", `${bodyMax}px`);
    // On a narrow screen the pill's words give way, never its Stop button.
    document.documentElement.style.setProperty("--bar-max", `${screen.availWidth}px`);
    // One path sizes the window: the root's own box, at most once a frame, only when it changed.
    const measure = createBarSizer(
      (width, height) => void tauriShell.invoke("place_bar", { width, height }),
      (run) => requestAnimationFrame(run),
    );
    new ResizeObserver(() => {
      const { width, height } = root.getBoundingClientRect();
      measure(width, height);
    }).observe(root);
  } else {
    window.addEventListener("keydown", (event) => {
      if (event.altKey && event.code === "Space") {
        event.preventDefault();
        active.toggle();
      }
    });
    active.toggle();
  }
}

function followBar(show: (state: ForwardedState) => void): void {
  // The bar forwards only changed frames, so a late or reloaded window asks for the latest once.
  if (inTauri()) void listenJson<ForwardedState>("overlay-state", show).then(() => tauriShell.invoke("forward_state"));
}

function startInk(): void {
  followBar(createInkView(root));
}

function startMascot(): void {
  const sheet = inTauri() ? tauriShell.invoke("mascot_sheet") : undefined;
  const show = createMascotView(root, tauriShell, (run) => requestAnimationFrame(run), sheet);
  show(initialState());
  followBar(show);
}

async function startSettings(): Promise<void> {
  // Keep settings code and styles out of the always-open bar and mascot WebViews.
  const [{ createSettingsView, tauriSettingsApi }, platform, settings] = await Promise.all([
    import("./settings/settingsWindow"),
    tauriShell.invoke("platform") as Promise<Platform>,
    tauriShell.invoke("get_settings") as Promise<Settings>,
  ]);
  const speech = await speechSourceFor(platform, tauriShell, () => speechLocale(settings.language, navigator.language));
  const view = await createSettingsView(root, tauriSettingsApi(platform, isNative(params)), params.get("pane") ?? "models", speech.available, speech.reason ?? undefined);
  listenJson<string>("show-pane", (pane) => void view.show(pane));
  listenJson<Settings>("settings-changed", (next) => view.update(next));
}

/** Setup offers Streaming on Windows. Linux cannot run it yet, and on a Mac it is picked in Settings. */
const streamingSetup: StreamingApi = {
  chosen: async () => ((await tauriShell.invoke("get_settings")) as Settings).taskModel === "gemini-live",
  choose: async (voiceSource, on) => {
    const settings = (await tauriShell.invoke("get_settings")) as Settings;
    const taskModel = on ? "gemini-live" : settings.taskModel === "gemini-live" ? "configured" : settings.taskModel;
    try {
      await tauriShell.invoke("save_settings", { settings: { ...settings, voiceSource, taskModel } });
    } catch (error) {
      throw new Error(String(error));
    }
  },
};

async function startWelcome(): Promise<void> {
  const platform = (await tauriShell.invoke("platform")) as Platform;
  await createWelcomeView(root, {
    platform: () => platform,
    permissions: async () => {
      try {
        return (await tauriShell.invoke("permission_status")) as Permissions;
      } catch (error) {
        throw new Error(String(error));
      }
    },
    openGuide: async () => void (await tauriShell.invoke("open_permission_guide")),
    resetPermission: async (permission) => {
      try {
        await tauriShell.invoke("reset_permission", { permission });
      } catch (error) {
        throw new Error(String(error));
      }
    },
    choice: async () => (await tauriShell.invoke("get_settings")) as Settings,
    keyStatus: async (provider) => (await tauriShell.invoke("key_status", { provider })) as KeyStatus,
    storeKey: async (variable, key) => {
      try {
        await tauriShell.invoke("store_key", { variable, key });
      } catch (error) {
        throw new Error(String(error));
      }
    },
    saveModel: async (change) => {
      try {
        const settings = (await tauriShell.invoke("get_settings")) as Settings;
        await tauriShell.invoke("save_settings", { settings: { ...settings, ...change } });
      } catch (error) {
        throw new Error(String(error));
      }
    },
    openShortcut: async () => ((await tauriShell.invoke("get_bindings")) as Record<string, string>)["toggle"] ?? "Alt+Space",
    voice: voiceSetupOn(platform),
    streaming: platform === "windows" ? streamingSetup : null,
    recheckKeys: async () => void (await tauriShell.invoke("recheck_keys")),
    dictation: platform === "mac" || new WebSpeechSource().available,
    close: () => void tauriShell.invoke("close_welcome"),
  });
}

const views: Record<string, () => void | Promise<void>> = {
  bar: startBar,
  ink: startInk,
  mascot: startMascot,
  settings: startSettings,
  welcome: startWelcome,
};
void (views[params.get("view") ?? "bar"] ?? startBar)();
