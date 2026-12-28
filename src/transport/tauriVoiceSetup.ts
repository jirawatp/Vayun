import { invoke } from "@tauri-apps/api/core";
import { listenJson } from "./tauriShell";
import type { VoiceKeeper } from "../ui/controller";
import type { VoiceKey, VoiceModels, VoiceSetupApi, VoiceSource } from "../ui/voiceChecklist";

async function readable<T>(command: Promise<T>): Promise<T> {
  try {
    return await command;
  } catch (error) {
    throw new Error(String(error));
  }
}

export const tauriVoiceSetup: VoiceSetupApi = {
  chosen: () => readable(invoke<VoiceSource>("voice_in_use")),
  key: (source) => readable(invoke<VoiceKey>("voice_key", { source })),
  choose: (source) => readable(invoke<void>("choose_voice", { source })),
  storeKey: (variable, key) => readable(invoke<void>("store_key", { variable, key })),
  models: (source) => readable(invoke<VoiceModels>("voice_models", { source })),
  download: (source) => readable(invoke<void>("download_voice_models", { source })),
  watchDownload: (heard) => void listenJson<{ done: number; total: number } | null>("voice-models", heard),
};

export const tauriVoiceKeeper: VoiceKeeper = {
  on: (source) => readable(invoke<void>("keep_voice_on", { source })),
  pictures: (source, pictures) => readable(invoke<void>("keep_voice_pictures", { source, pictures })),
};
