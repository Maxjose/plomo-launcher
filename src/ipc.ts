export type Language = "es" | "en";

export interface Settings {
  language: Language;
  memoryMb: number;
  alphaChannel: boolean;
  activeAccount: string | null;
}

export interface AppInfo {
  version: string;
  os: string;
  arch: string;
  dataDir: string;
  gameDir: string;
  portable: boolean;
  minMemoryMb: number;
  maxMemoryMb: number;
}

import { invoke } from "@tauri-apps/api/core";

const isTauri = (): boolean =>
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

const fallbackSettings: Settings = {
  language: "es",
  memoryMb: 4096,
  alphaChannel: false,
  activeAccount: null,
};

export async function fetchAppInfo(): Promise<AppInfo> {
  if (!isTauri()) {
    return {
      version: "0.1.0",
      os: "browser",
      arch: "x64",
      dataDir: "./data",
      gameDir: "./data/instances/PLOMO/minecraft",
      portable: false,
      minMemoryMb: 2048,
      maxMemoryMb: 32768,
    };
  }
  return invoke<AppInfo>("app_info");
}

export async function fetchSettings(): Promise<Settings> {
  if (!isTauri()) return { ...fallbackSettings };
  return invoke<Settings>("get_settings");
}

export async function persistSettings(settings: Settings): Promise<Settings> {
  if (!isTauri()) {
    Object.assign(fallbackSettings, settings);
    return { ...fallbackSettings };
  }
  return invoke<Settings>("save_settings", { settings });
}

export async function openGameFolder(): Promise<void> {
  if (!isTauri()) return;
  await invoke<void>("open_game_dir");
}
