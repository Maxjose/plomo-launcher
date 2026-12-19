import "@fontsource/barlow/400.css";
import "@fontsource/barlow/500.css";
import "@fontsource/barlow/600.css";
import "@fontsource/chakra-petch/600.css";
import "@fontsource/chakra-petch/700.css";
import "@fontsource/share-tech-mono/400.css";
import "./styles/main.css";

import bgUrl from "./assets/background.jpg";
import iconUrl from "./assets/icon.png";
import logoUrl from "./assets/logo.png";
import { t } from "./i18n";
import {
  type AppInfo,
  type Language,
  type Settings,
  fetchAppInfo,
  fetchSettings,
  openGameFolder,
  persistSettings,
} from "./ipc";

type ModalKind = "none" | "accounts" | "settings";

interface UiState {
  info: AppInfo;
  settings: Settings;
  modal: ModalKind;
  statusMessage: string | null;
}

function formatMemory(mb: number): string {
  return `${(mb / 1024).toFixed(mb % 1024 === 0 ? 0 : 2)} GB (${mb} MB)`;
}

function escapeHtml(text: string): string {
  return text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

async function bootstrap(): Promise<void> {
  const root = document.getElementById("app");
  if (!root) return;

  const [info, settings] = await Promise.all([fetchAppInfo(), fetchSettings()]);
  const state: UiState = {
    info,
    settings,
    modal: "none",
    statusMessage: null,
  };

  const updateSettings = async (patch: Partial<Settings>): Promise<void> => {
    const next = await persistSettings({ ...state.settings, ...patch });
    state.settings = next;
    document.documentElement.lang = next.language;
    render();
  };

  const render = (): void => {
    const lang = state.settings.language;
    const isAlpha = state.settings.alphaChannel;
    const statusText =
      state.statusMessage ??
      (isAlpha ? t(lang, "statusAlpha") : t(lang, "statusReady"));

    root.innerHTML = `
      <main class="shell" style="background-image: url('${bgUrl}')">
        <header class="topbar">
          <div class="topbar-brand">
            <img class="topbar-icon" src="${iconUrl}" alt="PLOMO" />
            <span class="badge ${isAlpha ? "badge--alpha" : ""}">
              ${isAlpha ? t(lang, "channelBadgeAlpha") : t(lang, "channelBadgeRelease")}
            </span>
          </div>
          <div class="topbar-actions">
            <button class="pill-btn" data-action="open-accounts" type="button">
              ${t(lang, "signIn")}
            </button>
            <button class="pill-btn" data-action="open-settings" type="button">
              ${t(lang, "settings")}
            </button>
          </div>
        </header>

        <section class="hero">
          <img class="hero-logo" src="${logoUrl}" alt="PLOMO" />
          <p class="status-line">${escapeHtml(statusText)}</p>
          <div class="progress-track" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow="0">
            <div class="progress-fill" style="width: 0%"></div>
          </div>
          <button class="cta-btn" data-action="primary" type="button">
            ${t(lang, "actionDownload")}
          </button>
        </section>

        <footer class="footer">
          <div class="footer-links">
            <button class="link-btn" data-action="check-updates" type="button">
              ${t(lang, "checkUpdates")}
            </button>
            <button class="link-btn" data-action="open-folder" type="button">
              ${t(lang, "openGameDir")}
            </button>
          </div>
          <div class="version-meta">
            Launcher v${escapeHtml(state.info.version)} · ${escapeHtml(state.info.os)}/${escapeHtml(state.info.arch)}
          </div>
        </footer>
      </main>
      ${state.modal === "accounts" ? renderAccountsModal(state) : ""}
      ${state.modal === "settings" ? renderSettingsModal(state) : ""}
    `;

    bindEvents(root, state, updateSettings, render);
  };

  document.documentElement.lang = state.settings.language;
  render();
}

function renderAccountsModal(state: UiState): string {
  const lang = state.settings.language;
  return `
    <div class="backdrop" data-action="backdrop-close">
      <div class="modal" role="dialog" aria-modal="true">
        <div class="modal-header">
          <h2 class="modal-title">${t(lang, "accountsTitle")}</h2>
          <button class="link-btn" data-action="close-modal" type="button">${t(lang, "close")}</button>
        </div>
        <p class="field-hint">${t(lang, "accountsDesc")}</p>
        <div class="stack-btns">
          <button class="pill-btn" type="button" disabled>${t(lang, "loginMicrosoft")}</button>
          <button class="pill-btn" type="button" disabled>${t(lang, "addOffline")}</button>
        </div>
        <p class="field-hint">${t(lang, "accountsPhaseNote")}</p>
      </div>
    </div>
  `;
}

function renderSettingsModal(state: UiState): string {
  const lang = state.settings.language;
  const maxMem = Math.min(state.info.maxMemoryMb, 16384);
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
          <p class="field-hint">${t(lang, "memoryHint")}</p>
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
          render();
          break;
        case "close-modal":
        case "backdrop-close":
          state.modal = "none";
          render();
          break;
        case "open-folder":
          void openGameFolder();
          break;
        case "toggle-alpha":
          void updateSettings({ alphaChannel: !state.settings.alphaChannel });
          break;
        case "check-updates":
        case "primary":
          state.statusMessage = null;
          render();
          break;
      }
    });
  });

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
