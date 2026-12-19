import "@fontsource/barlow/400.css";
import "@fontsource/barlow/500.css";
import "@fontsource/barlow/600.css";
import "@fontsource/chakra-petch/600.css";
import "@fontsource/chakra-petch/700.css";
import "@fontsource/share-tech-mono/400.css";
import "./styles/main.css";

import { getCurrentWindow } from "@tauri-apps/api/window";
import { relaunch } from "@tauri-apps/plugin-process";
import { check as checkLauncherUpdate, type Update as LauncherUpdate } from "@tauri-apps/plugin-updater";

import bgUrl from "./assets/background.jpg";
import iconUrl from "./assets/icon.png";
import logoUrl from "./assets/logo.png";
import { t } from "./i18n";
import {
  type AccountsSnapshot,
  type AppInfo,
  type DownloadProgress,
  type Language,
  type LaunchProgress,
  type PackSnapshot,
  type Settings,
  type V1MigrationInfo,
  type VerifyProgress,
  addOfflineAccount,
  cancelMicrosoftLogin,
  detectV1Migration,
  fetchAccounts,
  fetchAppInfo,
  fetchSettings,
  importV1Data,
  launchGame,
  listenLaunchProgress,
  listenLaunchState,
  listenPackProgress,
  listenVerifyProgress,
  loginMicrosoftAccount,
  openGameFolder,
  openLogsFolder,
  packCancel,
  packCheck,
  packInstall,
  packVerify,
  persistSettings,
  readLatestLog,
  removeAccount,
  selectAccount,
} from "./ipc";

type ModalKind = "none" | "accounts" | "settings" | "self-update";

interface UiState {
  info: AppInfo;
  settings: Settings;
  accounts: AccountsSnapshot;
  migration: V1MigrationInfo;
  settingsNotice: string | null;
  settingsError: string | null;
  launcherUpdate: LauncherUpdate | null;
  selfUpdatePercent: number;
  selfUpdateStatus: string;
  selfUpdateError: string | null;
  pack: PackSnapshot;
  downloadProgress: DownloadProgress | null;
  verifyProgress: VerifyProgress | null;
  launchPhase: "idle" | "preparing" | "running";
  launchProgress: LaunchProgress | null;
  msLoginBusy: boolean;
  confirmRemoveId: string | null;
  accountError: string | null;
  notice: string | null;
  noticeIsError: boolean;
  modal: ModalKind;
}

const ICON_MICROSOFT = `<svg class="account-icon" viewBox="0 0 16 16" fill="#ffffff" aria-hidden="true"><rect x="1" y="1" width="6.5" height="6.5"/><rect x="8.5" y="1" width="6.5" height="6.5"/><rect x="1" y="8.5" width="6.5" height="6.5"/><rect x="8.5" y="8.5" width="6.5" height="6.5"/></svg>`;
const ICON_OFFLINE = `<svg class="account-icon" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="8" cy="5.2" r="2.7"/><path d="M2.8 14c.6-2.7 2.5-4.2 5.2-4.2s4.6 1.5 5.2 4.2"/></svg>`;

function formatMemory(mb: number): string {
  return `${(mb / 1024).toFixed(mb % 1024 === 0 ? 0 : 2)} GB (${mb} MB)`;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function escapeHtml(text: string): string {
  return text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function computeProgressPercent(state: UiState): number {
  if (state.launchPhase === "preparing" && state.launchProgress) {
    return state.launchProgress.percent;
  }
  if (state.launchPhase === "running") return 100;
  if (state.pack.state === "installing") {
    if (state.launchProgress) return state.launchProgress.percent;
    if (state.downloadProgress) {
      const { completedBytes, totalBytes, completedFiles, totalFiles } = state.downloadProgress;
      if (totalBytes > 0) return Math.min(100, Math.round((completedBytes * 100) / totalBytes));
      if (totalFiles > 0) return Math.min(100, Math.round((completedFiles * 100) / totalFiles));
      return 100;
    }
  }
  if (state.pack.state === "verifying" && state.verifyProgress) {
    return state.verifyProgress.percent;
  }
  if (state.pack.state === "ready") return 100;
  return 0;
}

function computeStatus(state: UiState): { text: string; isError: boolean } {
  const lang = state.settings.language;
  const p = state.pack;

  if (state.launchPhase === "preparing") {
    return {
      text: state.launchProgress?.detail || t(lang, "statusPreparing"),
      isError: false,
    };
  }
  if (state.launchPhase === "running") {
    return { text: t(lang, "statusRunning"), isError: false };
  }
  if (state.notice) return { text: state.notice, isError: state.noticeIsError };

  switch (p.state) {
    case "idle":
    case "checking":
      return { text: t(lang, "statusChecking"), isError: false };
    case "download": {
      const ver = p.remoteVersion ? ` v${p.remoteVersion}` : "";
      return {
        text: `${t(lang, "statusDownloadReady")}${ver} · ${formatBytes(p.pendingBytes)}`,
        isError: false,
      };
    }
    case "update": {
      const ver = p.remoteVersion ? ` v${p.remoteVersion}` : "";
      return {
        text: `${t(lang, "statusUpdateReady")}${ver} · ${formatBytes(p.pendingBytes)}`,
        isError: false,
      };
    }
    case "ready": {
      const ver = p.installedVersion ? `v${p.installedVersion} · ` : "";
      return { text: `${ver}${t(lang, "statusReady")}`, isError: false };
    }
    case "installing": {
      if (state.launchProgress) {
        return { text: state.launchProgress.detail, isError: false };
      }
      if (state.downloadProgress) {
        const dp = state.downloadProgress;
        const speed = dp.speedBps > 0 ? ` · ${formatBytes(dp.speedBps)}/s` : "";
        return {
          text: `${t(lang, "statusInstalling")} ${formatBytes(dp.completedBytes)} / ${formatBytes(dp.totalBytes)} (${dp.completedFiles}/${dp.totalFiles})${speed}`,
          isError: false,
        };
      }
      return { text: t(lang, "statusInstalling"), isError: false };
    }
    case "verifying": {
      if (state.verifyProgress) {
        const vp = state.verifyProgress;
        return {
          text: `${t(lang, "statusVerifying")} ${vp.percent}% (${vp.checkedFiles}/${vp.totalFiles})`,
          isError: false,
        };
      }
      return { text: t(lang, "statusVerifying"), isError: false };
    }
    case "failed":
      if (p.canPlayOffline) {
        return { text: t(lang, "statusOffline"), isError: false };
      }
      return { text: p.error ?? "Error", isError: true };
  }
}

function computePrimaryButton(state: UiState): { label: string; disabled: boolean } {
  const lang = state.settings.language;
  if (state.launchPhase === "preparing") {
    return { label: t(lang, "actionPreparing"), disabled: true };
  }
  if (state.launchPhase === "running") {
    return { label: t(lang, "actionRunning"), disabled: true };
  }
  switch (state.pack.state) {
    case "idle":
    case "checking":
      return { label: t(lang, "actionChecking"), disabled: true };
    case "download":
      return { label: t(lang, "actionDownload"), disabled: false };
    case "update":
      return { label: t(lang, "actionUpdate"), disabled: false };
    case "ready":
      return { label: t(lang, "actionPlay"), disabled: false };
    case "installing":
      return { label: t(lang, "actionInstalling"), disabled: true };
    case "verifying":
      return { label: t(lang, "actionVerifying"), disabled: true };
    case "failed":
      return state.pack.canPlayOffline
        ? { label: t(lang, "actionPlay"), disabled: false }
        : { label: t(lang, "actionRetry"), disabled: false };
  }
}

async function bootstrap(): Promise<void> {
  const root = document.getElementById("app");
  if (!root) return;

  const [info, settings, accounts, migration] = await Promise.all([
    fetchAppInfo(),
    fetchSettings(),
    fetchAccounts(),
    detectV1Migration(),
  ]);
  const state: UiState = {
    info,
    settings,
    accounts,
    migration,
    settingsNotice: null,
    settingsError: null,
    launcherUpdate: null,
    selfUpdatePercent: 0,
    selfUpdateStatus: "",
    selfUpdateError: null,
    pack: {
      state: "checking",
      alphaChannel: settings.alphaChannel,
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
    },
    downloadProgress: null,
    verifyProgress: null,
    launchPhase: "idle",
    launchProgress: null,
    msLoginBusy: false,
    confirmRemoveId: null,
    accountError: null,
    notice: null,
    noticeIsError: false,
    modal: "none",
  };

  // Fast DOM-only updater for high-frequency progress events (avoids full re-render flicker).
  const patchProgressDom = (): void => {
    const pct = computeProgressPercent(state);
    const status = computeStatus(state);
    const fill = root.querySelector<HTMLElement>(".progress-fill");
    const track = root.querySelector<HTMLElement>(".progress-track");
    const line = root.querySelector<HTMLElement>(".status-line");
    if (fill) fill.style.width = `${pct}%`;
    if (track) track.setAttribute("aria-valuenow", String(pct));
    if (line) {
      line.textContent = status.text;
      line.classList.toggle("status-line--error", status.isError);
    }
  };

  await listenPackProgress((progress) => {
    state.downloadProgress = progress;
    patchProgressDom();
  });

  await listenVerifyProgress((progress) => {
    state.verifyProgress = progress;
    patchProgressDom();
  });

  await listenLaunchProgress((progress) => {
    state.launchProgress = progress;
    patchProgressDom();
  });

  await listenLaunchState((ev) => {
    if (ev.state === "running") {
      state.launchPhase = "running";
      state.notice = null;
      state.noticeIsError = false;
      if ("__TAURI_INTERNALS__" in window) {
        void getCurrentWindow().minimize();
      }
    } else if (ev.state === "exited") {
      state.launchPhase = "idle";
      state.launchProgress = null;
      state.notice = ev.error;
      state.noticeIsError = !!ev.error;
      if ("__TAURI_INTERNALS__" in window) {
        const win = getCurrentWindow();
        void win.unminimize().then(() => win.setFocus());
      }
    } else if (ev.state === "failed") {
      state.launchPhase = "idle";
      state.launchProgress = null;
      state.notice = ev.error;
      state.noticeIsError = true;
      if ("__TAURI_INTERNALS__" in window) {
        const win = getCurrentWindow();
        void win.unminimize().then(() => win.setFocus());
      }
    }
    render();
  });

  const runLaunch = async (): Promise<void> => {
    if (!state.accounts.activeAccountId) {
      state.accountError = t(state.settings.language, "accountRequired");
      state.modal = "accounts";
      render();
      return;
    }
    state.notice = null;
    state.noticeIsError = false;
    state.launchPhase = "preparing";
    state.launchProgress = { phase: "meta", percent: 2, detail: t(state.settings.language, "statusPreparing") };
    render();
    try {
      await launchGame();
    } catch (err) {
      state.launchPhase = "idle";
      state.launchProgress = null;
      state.notice = String(err);
      state.noticeIsError = true;
      render();
    }
  };

  const runMicrosoftLogin = async (): Promise<void> => {
    state.msLoginBusy = true;
    state.accountError = null;
    render();
    try {
      state.accounts = await loginMicrosoftAccount();
      state.msLoginBusy = false;
      state.accountError = null;
    } catch (err) {
      state.msLoginBusy = false;
      state.accountError = String(err);
    }
    render();
  };

  const runAddOffline = async (username: string): Promise<void> => {
    state.accountError = null;
    try {
      state.accounts = await addOfflineAccount(username);
    } catch (err) {
      state.accountError = String(err);
    }
    render();
  };

  const runSelectAccount = async (accountId: string): Promise<void> => {
    state.accountError = null;
    state.accounts = await selectAccount(accountId);
    render();
  };

  const runRemoveAccount = async (accountId: string): Promise<void> => {
    state.accountError = null;
    state.confirmRemoveId = null;
    state.accounts = await removeAccount(accountId);
    render();
  };

  const runCopyLog = async (): Promise<void> => {
    state.settingsNotice = null;
    state.settingsError = null;
    try {
      const text = await readLatestLog();
      await navigator.clipboard.writeText(text);
      state.settingsNotice = t(state.settings.language, "logCopied");
    } catch (err) {
      state.settingsError = String(err);
    }
    render();
  };

  const runImportV1 = async (): Promise<void> => {
    state.settingsNotice = null;
    state.settingsError = null;
    try {
      const outcome = await importV1Data();
      state.migration = await detectV1Migration();
      state.settingsNotice = `${t(state.settings.language, "migrateDone")} (${outcome.copiedFiles} ${t(state.settings.language, "filesWord")}).`;
    } catch (err) {
      state.settingsError = String(err);
    }
    render();
  };

  const runSelfUpdate = async (): Promise<void> => {
    const update = state.launcherUpdate;
    if (!update) return;
    const lang = state.settings.language;
    state.modal = "self-update";
    state.selfUpdatePercent = 0;
    state.selfUpdateError = null;
    state.selfUpdateStatus = t(lang, "launcherUpdateDownloading");
    render();

    let downloaded = 0;
    let total = 0;
    try {
      await update.downloadAndInstall((event) => {
        if (event.event === "Started") {
          total = event.data.contentLength ?? 0;
          downloaded = 0;
        } else if (event.event === "Progress") {
          downloaded += event.data.chunkLength;
          if (total > 0) {
            state.selfUpdatePercent = Math.min(100, Math.round((downloaded * 100) / total));
          }
          const fill = root.querySelector<HTMLElement>("#selfUpdateFill");
          if (fill) fill.style.width = `${state.selfUpdatePercent}%`;
        } else if (event.event === "Finished") {
          state.selfUpdatePercent = 100;
          state.selfUpdateStatus = t(lang, "launcherUpdateRestarting");
          render();
        }
      });
      await relaunch();
    } catch (err) {
      state.selfUpdateError = String(err);
      render();
    }
  };

  const checkForLauncherSelfUpdate = async (): Promise<void> => {
    if (!("__TAURI_INTERNALS__" in window) || state.info.portable) return;
    try {
      const update = await checkLauncherUpdate();
      if (update) {
        state.launcherUpdate = update;
        render();
      }
    } catch {
      // Silent: launcher update endpoint may be offline or not yet published.
    }
  };

  const runCheck = async (): Promise<void> => {
    state.notice = null;
    state.downloadProgress = null;
    state.verifyProgress = null;
    state.pack = { ...state.pack, state: "checking", error: null };
    render();
    try {
      state.pack = await packCheck();
    } catch (err) {
      state.pack = { ...state.pack, state: "failed", error: String(err) };
    }
    render();
  };

  const runInstall = async (): Promise<void> => {
    state.notice = null;
    state.noticeIsError = false;
    state.launchProgress = null;
    state.downloadProgress = {
      completedBytes: 0,
      totalBytes: state.pack.pendingBytes,
      completedFiles: 0,
      totalFiles: state.pack.pendingFiles,
      speedBps: 0,
    };
    state.pack = { ...state.pack, state: "installing", error: null };
    render();
    try {
      state.pack = await packInstall();
      state.downloadProgress = null;
      state.launchProgress = null;
    } catch (err) {
      state.downloadProgress = null;
      state.launchProgress = null;
      state.pack = { ...state.pack, state: "failed", error: String(err) };
    }
    render();
  };

  const runVerify = async (): Promise<void> => {
    state.modal = "none";
    state.notice = null;
    state.verifyProgress = { percent: 0, checkedFiles: 0, totalFiles: state.pack.totalFiles };
    state.pack = { ...state.pack, state: "verifying", error: null };
    render();
    try {
      const outcome = await packVerify();
      state.verifyProgress = null;
      state.pack = outcome.snapshot;
      const lang = state.settings.language;
      state.notice =
        outcome.mismatches === 0
          ? t(lang, "statusVerifyOk")
          : `${outcome.mismatches} ${t(lang, "statusVerifyFound")}`;
    } catch (err) {
      state.verifyProgress = null;
      state.pack = { ...state.pack, state: "failed", error: String(err) };
    }
    render();
  };

  const updateSettings = async (patch: Partial<Settings>): Promise<void> => {
    const channelChanged =
      patch.alphaChannel !== undefined && patch.alphaChannel !== state.settings.alphaChannel;
    const next = await persistSettings({ ...state.settings, ...patch });
    state.settings = next;
    document.documentElement.lang = next.language;
    render();
    if (channelChanged) {
      await runCheck();
    }
  };

  const render = (): void => {
    const lang = state.settings.language;
    const isAlpha = state.settings.alphaChannel;
    const status = computeStatus(state);
    const pct = computeProgressPercent(state);
    const primary = computePrimaryButton(state);
    const isBusy = state.pack.state === "installing" || state.pack.state === "verifying";

    const packVersionTag = state.pack.installedVersion
      ? `${t(lang, "installedPrefix")} v${state.pack.installedVersion}${state.pack.installedChannel === "alpha" ? " (alpha)" : ""} · `
      : "";

    const activeAcc = state.accounts.accounts.find(
      (a) => a.id === state.accounts.activeAccountId,
    );
    const accountBtnContent = activeAcc
      ? `${activeAcc.kind === "microsoft" ? ICON_MICROSOFT : ICON_OFFLINE}<span>${escapeHtml(activeAcc.username)}</span>`
      : escapeHtml(t(lang, "signIn"));

    root.innerHTML = `
      <main class="shell">
        <img class="shell-bg" src="${bgUrl}" alt="" aria-hidden="true" />
        <header class="topbar" data-tauri-drag-region>
          <div class="topbar-brand" data-tauri-drag-region>
            <img class="topbar-icon" src="${iconUrl}" alt="PLOMO" data-tauri-drag-region />
            <span class="badge ${isAlpha ? "badge--alpha" : ""}" data-tauri-drag-region>
              ${isAlpha ? t(lang, "channelBadgeAlpha") : t(lang, "channelBadgeRelease")}
            </span>
          </div>
          <div class="topbar-actions">
            <button class="pill-btn" data-action="open-accounts" type="button">
              ${accountBtnContent}
            </button>
            <button class="pill-btn" data-action="open-settings" type="button">
              ${t(lang, "settings")}
            </button>
            <div class="win-controls">
              <button class="win-btn" data-action="win-minimize" type="button" aria-label="Minimizar">
                <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="square">
                  <line x1="3" y1="9" x2="13" y2="9" />
                </svg>
              </button>
              <button class="win-btn win-btn--close" data-action="win-close" type="button" aria-label="Cerrar">
                <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="square">
                  <line x1="3.5" y1="3.5" x2="12.5" y2="12.5" />
                  <line x1="12.5" y1="3.5" x2="3.5" y2="12.5" />
                </svg>
              </button>
            </div>
          </div>
        </header>

        ${
          state.launcherUpdate
            ? `<div class="update-banner">
                 <span>${t(lang, "launcherUpdateReady")} <strong>v${escapeHtml(state.launcherUpdate.version)}</strong></span>
                 <button class="update-banner-btn" type="button" data-action="start-self-update">${t(lang, "launcherUpdateAction")}</button>
               </div>`
            : ""
        }

        <section class="hero">
          <img class="hero-logo" src="${logoUrl}" alt="PLOMO" />
          <p class="status-line ${status.isError ? "status-line--error" : ""}">${escapeHtml(status.text)}</p>
          <div class="progress-track" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${pct}">
            <div class="progress-fill" style="width: ${pct}%"></div>
          </div>
          <div class="cta-row">
            <button class="cta-btn" data-action="primary" type="button" ${primary.disabled ? "disabled" : ""}>
              ${primary.label}
            </button>
            ${
              isBusy
                ? `<button class="cancel-btn" data-action="cancel" type="button">${t(lang, "cancel")}</button>`
                : ""
            }
          </div>
        </section>

        <footer class="footer">
          <div class="footer-links">
            <button class="link-btn" data-action="check-updates" type="button" ${isBusy ? "disabled" : ""}>
              ${t(lang, "checkUpdates")}
            </button>
            <button class="link-btn" data-action="open-folder" type="button">
              ${t(lang, "openGameDir")}
            </button>
          </div>
          <div class="version-meta">
            ${escapeHtml(packVersionTag)}Launcher v${escapeHtml(state.info.version)} · ${escapeHtml(state.info.os)}/${escapeHtml(state.info.arch)}
          </div>
        </footer>
      </main>
      ${state.modal === "accounts" ? renderAccountsModal(state) : ""}
      ${state.modal === "settings" ? renderSettingsModal(state) : ""}
      ${state.modal === "self-update" ? renderSelfUpdateModal(state) : ""}
    `;

    bindEvents(
      root,
      state,
      updateSettings,
      runCheck,
      runInstall,
      runVerify,
      runLaunch,
      runMicrosoftLogin,
      runAddOffline,
      runSelectAccount,
      runRemoveAccount,
      runCopyLog,
      runImportV1,
      runSelfUpdate,
      render,
    );
  };

  document.documentElement.lang = state.settings.language;
  render();
  void runCheck();
  void checkForLauncherSelfUpdate();
}

function renderSelfUpdateModal(state: UiState): string {
  const lang = state.settings.language;
  const ver = state.launcherUpdate ? `v${state.launcherUpdate.version}` : "";
  return `
    <div class="backdrop">
      <div class="modal" role="dialog" aria-modal="true">
        <div class="modal-header">
          <h2 class="modal-title">${t(lang, "launcherUpdateTitle")} ${escapeHtml(ver)}</h2>
          ${state.selfUpdateError ? `<button class="link-btn" data-action="close-modal" type="button">${t(lang, "close")}</button>` : ""}
        </div>
        <p class="status-line" style="margin-bottom:12px">${escapeHtml(state.selfUpdateStatus)}</p>
        <div class="progress-track" style="max-width:100%">
          <div class="progress-fill" id="selfUpdateFill" style="width:${state.selfUpdatePercent}%"></div>
        </div>
        ${state.selfUpdateError ? `<div class="error-box">${escapeHtml(state.selfUpdateError)}</div>` : ""}
      </div>
    </div>
  `;
}

function renderAccountsModal(state: UiState): string {
  const lang = state.settings.language;
  const rows =
    state.accounts.accounts.length === 0
      ? `<p class="field-hint">${t(lang, "accountsEmpty")}</p>`
      : `<div class="account-list">${state.accounts.accounts
          .map((acc) => {
            const isActive = acc.id === state.accounts.activeAccountId;
            return `
              <div class="account-row ${isActive ? "account-row--active" : ""}">
                <div class="account-info">
                  ${acc.kind === "microsoft" ? ICON_MICROSOFT : ICON_OFFLINE}
                  <span class="account-name">${escapeHtml(acc.username)}</span>
                  <span class="account-tag ${acc.kind === "microsoft" ? "account-tag--ms" : ""}">
                    ${acc.kind === "microsoft" ? "Microsoft" : "Offline"}
                  </span>
                </div>
                <div class="account-actions">
                  ${
                    state.confirmRemoveId === acc.id
                      ? `<button class="link-btn link-btn--danger" type="button" data-confirm-remove="${escapeHtml(acc.id)}">${t(lang, "accountConfirmRemove")}</button>
                         <button class="link-btn" type="button" data-action="cancel-remove">${t(lang, "cancel")}</button>`
                      : `${
                          isActive
                            ? `<span class="account-tag account-tag--ms">${t(lang, "accountActive")}</span>`
                            : `<button class="link-btn" type="button" data-select-account="${escapeHtml(acc.id)}">${t(lang, "accountUse")}</button>`
                        }
                        <button class="link-btn" type="button" data-remove-account="${escapeHtml(acc.id)}">${t(lang, "accountRemove")}</button>`
                  }
                </div>
              </div>
            `;
          })
          .join("")}</div>`;

  return `
    <div class="backdrop" data-action="backdrop-close">
      <div class="modal" role="dialog" aria-modal="true">
        <div class="modal-header">
          <h2 class="modal-title">${t(lang, "accountsTitle")}</h2>
          <button class="link-btn" data-action="close-modal" type="button">${t(lang, "close")}</button>
        </div>
        <p class="field-hint" style="margin-top:0">${t(lang, "accountsDesc")}</p>
        ${rows}
        <div class="stack-btns">
          ${
            state.msLoginBusy
              ? `<p class="field-hint" style="margin:0">${t(lang, "loginWaiting")}</p>
                 <button class="pill-btn" type="button" data-action="cancel-ms-login">${t(lang, "cancel")}</button>`
              : `<button class="pill-btn" type="button" data-action="login-ms">${t(lang, "loginMicrosoft")}</button>`
          }
        </div>
        <form class="offline-form" id="offlineForm">
          <input
            class="text-input"
            id="offlineUsername"
            type="text"
            maxlength="16"
            autocomplete="off"
            placeholder="${escapeHtml(t(lang, "offlinePlaceholder"))}"
          />
          <button class="pill-btn" type="submit">${t(lang, "addOffline")}</button>
        </form>
        ${state.accountError ? `<div class="error-box">${escapeHtml(state.accountError)}</div>` : ""}
      </div>
    </div>
  `;
}

function renderSettingsModal(state: UiState): string {
  const lang = state.settings.language;
  const maxMem = state.info.maxMemoryMb;
  const totalGb = state.info.totalMemoryMb > 0 ? `${(state.info.totalMemoryMb / 1024).toFixed(0)} GB` : "";
  const canVerify =
    state.pack.state !== "installing" &&
    state.pack.state !== "verifying" &&
    state.pack.state !== "checking";

  const migrationBlock = state.migration.available
    ? `
        <div class="field">
          <div class="toggle-row">
            <div>
              <div class="field-label" style="margin-bottom:2px">${t(lang, "migrateTitle")}</div>
              <p class="field-hint" style="margin:0">${t(lang, "migrateHint")}</p>
            </div>
            <button class="pill-btn" type="button" data-action="import-v1">
              ${t(lang, "migrateButton")}
            </button>
          </div>
        </div>
      `
    : "";

  return `
    <div class="backdrop" data-action="backdrop-close">
      <div class="modal" role="dialog" aria-modal="true">
        <div class="modal-header">
          <h2 class="modal-title">${t(lang, "settingsTitle")}</h2>
          <button class="link-btn" data-action="close-modal" type="button">${t(lang, "close")}</button>
        </div>

        <div class="field">
          <div class="field-label">
            <span>${t(lang, "languageLabel")}</span>
          </div>
          <div class="seg-group">
            <button class="seg-btn ${lang === "es" ? "seg-btn--active" : ""}" data-lang-choice="es" type="button">Español</button>
            <button class="seg-btn ${lang === "en" ? "seg-btn--active" : ""}" data-lang-choice="en" type="button">English</button>
          </div>
        </div>

        <div class="field">
          <div class="field-label">
            <span>${t(lang, "memoryLabel")}</span>
            <span class="field-value" id="memValue">${formatMemory(state.settings.memoryMb)}</span>
          </div>
          <input
            class="range-input"
            id="memSlider"
            type="range"
            min="${state.info.minMemoryMb}"
            max="${maxMem}"
            step="256"
            value="${Math.min(state.settings.memoryMb, maxMem)}"
          />
          <p class="field-hint">${t(lang, "memoryHint")}${totalGb ? ` (RAM: ${totalGb})` : ""}</p>
        </div>

        <div class="field">
          <div class="toggle-row">
            <div>
              <div class="field-label" style="margin-bottom:2px">${t(lang, "alphaLabel")}</div>
              <p class="field-hint" style="margin:0">${t(lang, "alphaHint")}</p>
            </div>
            <button
              class="switch"
              type="button"
              role="switch"
              aria-checked="${state.settings.alphaChannel}"
              data-action="toggle-alpha"
            ></button>
          </div>
        </div>

        <div class="field">
          <div class="toggle-row">
            <div>
              <div class="field-label" style="margin-bottom:2px">${t(lang, "verifyFiles")}</div>
              <p class="field-hint" style="margin:0">${t(lang, "verifyHint")}</p>
            </div>
            <button class="pill-btn" type="button" data-action="verify-files" ${canVerify ? "" : "disabled"}>
              ${t(lang, "verifyButton")}
            </button>
          </div>
        </div>

        ${migrationBlock}

        <div class="field">
          <div class="field-label"><span>${t(lang, "diagnosticsLabel")}</span></div>
          <div class="inline-actions">
            <button class="pill-btn" type="button" data-action="open-logs">${t(lang, "openLogs")}</button>
            <button class="pill-btn" type="button" data-action="copy-log">${t(lang, "copyLog")}</button>
          </div>
          ${state.settingsNotice ? `<div class="info-box">${escapeHtml(state.settingsNotice)}</div>` : ""}
          ${state.settingsError ? `<div class="error-box">${escapeHtml(state.settingsError)}</div>` : ""}
        </div>

        <div class="field" style="margin-bottom:0">
          <div class="field-label"><span>${t(lang, "dataDirLabel")}</span></div>
          <div class="mono-box">${escapeHtml(state.info.gameDir)}</div>
        </div>
      </div>
    </div>
  `;
}

function bindEvents(
  root: HTMLElement,
  state: UiState,
  updateSettings: (patch: Partial<Settings>) => Promise<void>,
  runCheck: () => Promise<void>,
  runInstall: () => Promise<void>,
  runVerify: () => Promise<void>,
  runLaunch: () => Promise<void>,
  runMicrosoftLogin: () => Promise<void>,
  runAddOffline: (username: string) => Promise<void>,
  runSelectAccount: (accountId: string) => Promise<void>,
  runRemoveAccount: (accountId: string) => Promise<void>,
  runCopyLog: () => Promise<void>,
  runImportV1: () => Promise<void>,
  runSelfUpdate: () => Promise<void>,
  render: () => void,
): void {
  root.querySelectorAll<HTMLElement>("[data-action]").forEach((el) => {
    el.addEventListener("click", (ev) => {
      const action = el.dataset.action;
      if (action === "backdrop-close" && ev.target !== el) return;
      switch (action) {
        case "open-accounts":
          state.modal = "accounts";
          render();
          break;
        case "open-settings":
          state.modal = "settings";
          state.settingsNotice = null;
          state.settingsError = null;
          render();
          break;
        case "close-modal":
        case "backdrop-close":
          state.modal = "none";
          state.confirmRemoveId = null;
          state.settingsNotice = null;
          state.settingsError = null;
          render();
          break;
        case "cancel-remove":
          state.confirmRemoveId = null;
          render();
          break;
        case "open-folder":
          void openGameFolder();
          break;
        case "open-logs":
          void openLogsFolder();
          break;
        case "copy-log":
          void runCopyLog();
          break;
        case "import-v1":
          void runImportV1();
          break;
        case "start-self-update":
          void runSelfUpdate();
          break;
        case "toggle-alpha":
          void updateSettings({ alphaChannel: !state.settings.alphaChannel });
          break;
        case "check-updates":
          void runCheck();
          break;
        case "verify-files":
          void runVerify();
          break;
        case "cancel":
          void packCancel();
          break;
        case "login-ms":
          void runMicrosoftLogin();
          break;
        case "cancel-ms-login":
          void cancelMicrosoftLogin();
          break;
        case "win-minimize":
          if ("__TAURI_INTERNALS__" in window) void getCurrentWindow().minimize();
          break;
        case "win-close":
          if ("__TAURI_INTERNALS__" in window) void getCurrentWindow().close();
          break;
        case "primary": {
          const s = state.pack.state;
          if (s === "download" || s === "update") {
            void runInstall();
          } else if (s === "failed" && !state.pack.canPlayOffline) {
            void runCheck();
          } else if (s === "ready" || (s === "failed" && state.pack.canPlayOffline)) {
            void runLaunch();
          }
          break;
        }
      }
    });
  });

  root.querySelectorAll<HTMLButtonElement>("[data-select-account]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const id = btn.dataset.selectAccount;
      if (id) void runSelectAccount(id);
    });
  });

  root.querySelectorAll<HTMLButtonElement>("[data-remove-account]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const id = btn.dataset.removeAccount;
      if (id) {
        state.confirmRemoveId = id;
        render();
      }
    });
  });

  root.querySelectorAll<HTMLButtonElement>("[data-confirm-remove]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const id = btn.dataset.confirmRemove;
      if (id) void runRemoveAccount(id);
    });
  });

  const offlineForm = root.querySelector<HTMLFormElement>("#offlineForm");
  const offlineInput = root.querySelector<HTMLInputElement>("#offlineUsername");
  if (offlineForm && offlineInput) {
    offlineForm.addEventListener("submit", (ev) => {
      ev.preventDefault();
      void runAddOffline(offlineInput.value);
    });
  }

  root.querySelectorAll<HTMLButtonElement>("[data-lang-choice]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const choice = btn.dataset.langChoice as Language;
      if (choice && choice !== state.settings.language) {
        void updateSettings({ language: choice });
      }
    });
  });

  const slider = root.querySelector<HTMLInputElement>("#memSlider");
  const label = root.querySelector<HTMLElement>("#memValue");
  if (slider && label) {
    slider.addEventListener("input", () => {
      label.textContent = formatMemory(Number(slider.value));
    });
    slider.addEventListener("change", () => {
      void updateSettings({ memoryMb: Number(slider.value) });
    });
  }
}

void bootstrap();
