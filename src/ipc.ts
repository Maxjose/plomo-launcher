import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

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
  totalMemoryMb: number;
  minMemoryMb: number;
  maxMemoryMb: number;
}

export interface V1MigrationInfo {
  available: boolean;
  sourceDir: string | null;
  items: string[];
  alreadyMigrated: boolean;
}

export interface MigrationOutcome {
  copiedFiles: number;
  skippedFiles: number;
}

export type PackState =
  | "idle"
  | "checking"
  | "download"
  | "update"
  | "ready"
  | "installing"
  | "verifying"
  | "failed";

export interface PackSnapshot {
  state: PackState;
  alphaChannel: boolean;
  remoteVersion: string | null;
  installedVersion: string | null;
  installedChannel: string | null;
  minecraft: string | null;
  loader: string | null;
  java: number | null;
  pendingFiles: number;
  pendingBytes: number;
  totalFiles: number;
  canPlayOffline: boolean;
  error: string | null;
}

export interface DownloadProgress {
  completedBytes: number;
  totalBytes: number;
  completedFiles: number;
  totalFiles: number;
  speedBps: number;
}

export interface VerifyProgress {
  percent: number;
  checkedFiles: number;
  totalFiles: number;
}

export interface VerifyOutcome {
  mismatches: number;
  snapshot: PackSnapshot;
}

export interface LaunchProgress {
  phase: string;
  percent: number;
  detail: string;
}

export interface LaunchStateEvent {
  state: "running" | "exited" | "failed";
  exitCode: number | null;
  logFile: string | null;
  error: string | null;
}

export type AccountKind = "microsoft" | "offline";

export interface AccountRecord {
  id: string;
  kind: AccountKind;
  username: string;
  uuid: string;
  skinUrl: string | null;
  expiresAt: number | null;
}

export interface AccountsSnapshot {
  accounts: AccountRecord[];
  activeAccountId: string | null;
}

const isTauri = (): boolean =>
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

const fallbackSettings: Settings = {
  language: "es",
  memoryMb: 4096,
  alphaChannel: false,
  activeAccount: null,
};

const fallbackPack: PackSnapshot = {
  state: "idle",
  alphaChannel: false,
  remoteVersion: null,
  installedVersion: null,
  installedChannel: null,
  minecraft: null,
  loader: null,
  java: null,
  pendingFiles: 0,
  pendingBytes: 0,
  totalFiles: 0,
  canPlayOffline: false,
  error: null,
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
      totalMemoryMb: 16384,
      minMemoryMb: 2048,
      maxMemoryMb: 14336,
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

export async function openLogsFolder(): Promise<void> {
  if (!isTauri()) return;
  await invoke<void>("open_logs_dir");
}

export async function readLatestLog(): Promise<string> {
  if (!isTauri()) return "";
  return invoke<string>("read_latest_log");
}

export async function detectV1Migration(): Promise<V1MigrationInfo> {
  if (!isTauri()) {
    return { available: false, sourceDir: null, items: [], alreadyMigrated: false };
  }
  return invoke<V1MigrationInfo>("detect_v1_migration");
}

export async function importV1Data(): Promise<MigrationOutcome> {
  if (!isTauri()) return { copiedFiles: 0, skippedFiles: 0 };
  return invoke<MigrationOutcome>("import_v1_data");
}

export async function packCheck(): Promise<PackSnapshot> {
  if (!isTauri()) return { ...fallbackPack };
  return invoke<PackSnapshot>("pack_check");
}

export async function packInstall(): Promise<PackSnapshot> {
  if (!isTauri()) return { ...fallbackPack };
  return invoke<PackSnapshot>("pack_install");
}

export async function packVerify(): Promise<VerifyOutcome> {
  if (!isTauri()) return { mismatches: 0, snapshot: { ...fallbackPack } };
  return invoke<VerifyOutcome>("pack_verify");
}

export async function packCancel(): Promise<void> {
  if (!isTauri()) return;
  await invoke<void>("pack_cancel");
}

export async function listenPackProgress(
  handler: (progress: DownloadProgress) => void,
): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  return listen<DownloadProgress>("pack://progress", (event) => {
    handler(event.payload);
  });
}

export async function listenVerifyProgress(
  handler: (progress: VerifyProgress) => void,
): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  return listen<VerifyProgress>("pack://verify-progress", (event) => {
    handler(event.payload);
  });
}

export async function launchGame(): Promise<string> {
  if (!isTauri()) return "";
  return invoke<string>("launch_game");
}

export async function fetchAccounts(): Promise<AccountsSnapshot> {
  if (!isTauri()) return { accounts: [], activeAccountId: null };
  return invoke<AccountsSnapshot>("accounts_list");
}

export async function addOfflineAccount(username: string): Promise<AccountsSnapshot> {
  if (!isTauri()) return { accounts: [], activeAccountId: null };
  return invoke<AccountsSnapshot>("account_add_offline", { username });
}

export async function loginMicrosoftAccount(): Promise<AccountsSnapshot> {
  if (!isTauri()) return { accounts: [], activeAccountId: null };
  return invoke<AccountsSnapshot>("account_login_microsoft");
}

export async function cancelMicrosoftLogin(): Promise<void> {
  if (!isTauri()) return;
  await invoke<void>("account_cancel_login");
}

export async function selectAccount(accountId: string): Promise<AccountsSnapshot> {
  if (!isTauri()) return { accounts: [], activeAccountId: null };
  return invoke<AccountsSnapshot>("account_select", { accountId });
}

export async function removeAccount(accountId: string): Promise<AccountsSnapshot> {
  if (!isTauri()) return { accounts: [], activeAccountId: null };
  return invoke<AccountsSnapshot>("account_remove", { accountId });
}

export async function listenLaunchProgress(
  handler: (progress: LaunchProgress) => void,
): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  return listen<LaunchProgress>("launch://progress", (event) => {
    handler(event.payload);
  });
}

export async function listenLaunchState(
  handler: (ev: LaunchStateEvent) => void,
): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  return listen<LaunchStateEvent>("launch://state", (event) => {
    handler(event.payload);
  });
}
