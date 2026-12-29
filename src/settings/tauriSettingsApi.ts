import { invoke } from "@tauri-apps/api/core";
import type { Platform } from "../core/shortcuts";
import { askReach } from "../ui/voiceReach";
import type { VoiceKey } from "../ui/voiceChecklist";
import type { AppNotes, BrainId, BrainStatus, HistoryItem, KeyStatus, LocalModelStatus, Settings, SettingsApi, UpdateStatus } from "./api";

/** A command's failure as a message a person can read. */
async function readable<T>(command: Promise<T>): Promise<T> {
  try {
    return await command;
  } catch (error) {
    throw new Error(String(error));
  }
}

function notesCall(command: string, args: Record<string, unknown>): Promise<AppNotes> {
  return readable(invoke<AppNotes>(command, args));
}

export function tauriSettingsApi(platform: Platform, native = false): SettingsApi {
  return {
    load: () => invoke<Settings>("get_settings"),
    save: (settings) => readable(invoke<void>("save_settings", { settings })),
    bindings: () => invoke<Record<string, string>>("get_bindings"),
    platform: () => platform,
    native: () => native,
    history: () => invoke<HistoryItem[]>("list_history"),
    clearHistory: () => invoke<void>("clear_history"),
    keyStatus: (provider) => invoke<KeyStatus>("key_status", { provider }),
    brainStatus: () => invoke<Record<BrainId, BrainStatus>>("brain_status"),
    storeKey: (variable, key) => invoke<void>("store_key", { variable, key }),
    decisionKeyStatus: (provider, address) => invoke<boolean>("decision_key_status", { provider, address }),
    storeDecisionKey: (provider, address, key) => invoke<void>("store_decision_key", { provider, address, key }),
    testDecisionKey: (provider, address, key, model) => invoke<void>("test_decision_key", { provider, address, key, model }),
    updateStatus: () => invoke<UpdateStatus>("update_status"),
    openUpdate: async () => {
      try {
        await invoke("open_update");
      } catch (error) {
        throw new Error(String(error));
      }
    },
    appNotes: () => notesCall("get_app_notes", {}),
    addAppNote: (app, note) => notesCall("add_app_note", { app, note }),
    removeAppNote: (app, index) => notesCall("remove_app_note", { app, index }),
    setNeverSendNotes: (on) => notesCall("set_never_send_notes", { on }),
    runningApps: () => readable(invoke<string[]>("list_running_apps")),
    voiceReach: (source) => askReach({ windows: platform === "windows", key: (asked) => invoke<VoiceKey>("voice_key", { source: asked }) }, source),
    localModelStatus: () => invoke<LocalModelStatus>("local_model_status"),
    startAtLogin: () => readable(invoke<boolean>("start_at_login")),
    setStartAtLogin: (on) => readable(invoke<void>("set_start_at_login", { on })),
  };
}
