<script lang="ts">
import { listen } from "@tauri-apps/api/event";
import { onMount, tick } from "svelte";
import type {
  EngineSpec,
  ResultMode,
  Settings,
  ThemePreference,
  TranslateProvider,
  UiLanguage,
  WebviewProfile,
} from "$contracts";
import { type AppStatus, api } from "./lib/api";
import { orderEngines } from "./lib/engines";
import { formatHotkeyEvent, formatLiveModifiers, isEscapeKey } from "./lib/hotkey";
import { tr } from "./lib/i18n.svelte";
import {
  analyzeOcrLanguages,
  parseLanguageList,
  primarySubtag,
  WINDOWS_RU_OCR_CMD,
} from "./lib/ocr-diagnostics";
import { cloneSettings, createPersistQueue } from "./lib/settings-queue";
import { applyTheme } from "./lib/theme";

const targetLangs = $derived([
  { code: "ru", label: tr("Russian (ru)", "Русский (ru)") },
  { code: "en", label: tr("English (en)", "Английский (en)") },
  { code: "de", label: tr("German (de)", "Немецкий (de)") },
  { code: "fr", label: tr("French (fr)", "Французский (fr)") },
  { code: "es", label: tr("Spanish (es)", "Испанский (es)") },
  { code: "ja", label: tr("Japanese (ja)", "Японский (ja)") },
  { code: "zh", label: tr("Chinese (zh)", "Китайский (zh)") },
  { code: "ko", label: tr("Korean (ko)", "Корейский (ko)") },
  { code: "uk", label: tr("Ukrainian (uk)", "Украинский (uk)") },
  { code: "tr", label: tr("Turkish (tr)", "Турецкий (tr)") },
]);

let status = $state<AppStatus | null>(null);
let engines = $state<EngineSpec[]>([]);
let settings = $state<Settings | null>(null);
let loading = $state(true);
let saving = $state(false);
let saveNotice = $state<string | null>(null);
let error = $state<string | null>(null);

let hotkeyDraft = $state("");
let hotkeyPreview = $state<string | null>(null);
let hotkeyHint = $state<string | null>(null);
let capturingHotkey = $state(false);
let hotkeyInputEl = $state<HTMLInputElement | null>(null);

let resetDialog = $state<HTMLDialogElement | null>(null);

let ocrLanguagesText = $state("");
let ocrNotice = $state<string | null>(null);
let checkingOcr = $state(false);
let copiedCmd = $state(false);
let copiedWayland = $state(false);

let saveTimer: ReturnType<typeof setTimeout> | null = null;
let cmdTimer: ReturnType<typeof setTimeout> | null = null;
let waylandTimer: ReturnType<typeof setTimeout> | null = null;
const persistQueue = createPersistQueue();

function syncTheme(s: Settings | null, st: AppStatus | null) {
  applyTheme(s?.theme ?? "system", {
    accentHex: st?.accentHex ?? null,
    accentLightHex: st?.accentLightHex ?? null,
    supportsMica: st?.supportsMica ?? false,
  });
}

function hydrateFromSettings(s: Settings) {
  settings = s;
  if (!capturingHotkey) {
    hotkeyDraft = s.hotkey;
  }
  ocrLanguagesText = s.ocrLanguages.join(", ");
  syncTheme(s, status);
}

async function load() {
  loading = true;
  error = null;
  try {
    const [st, eng, s] = await Promise.all([api.status(), api.engines(), api.settings()]);
    status = st;
    engines = eng;
    hydrateFromSettings(s);
  } catch (e) {
    error = String(e);
  } finally {
    loading = false;
  }
}

onMount(() => {
  let disposed = false;
  let unlistenHotkey: (() => void) | undefined;
  let unlistenSettings: (() => void) | undefined;
  const onFocus = () => void refreshStatus();
  window.addEventListener("focus", onFocus);

  void (async () => {
    const u = await listen<Settings>("settings:changed", (ev) => {
      if (!disposed) {
        hydrateFromSettings(ev.payload);
      }
    });
    if (disposed) {
      u();
      return;
    }
    unlistenSettings = u;
    const stop = await listen("hotkey:changed", () => void refreshStatus());
    if (disposed) {
      stop();
      return;
    }
    unlistenHotkey = stop;
    await load();
  })();

  return () => {
    disposed = true;
    window.removeEventListener("focus", onFocus);
    unlistenSettings?.();
    unlistenHotkey?.();
    if (capturingHotkey) {
      void api.hotkeyResume();
    }
    if (saveTimer) clearTimeout(saveTimer);
    if (cmdTimer) clearTimeout(cmdTimer);
    if (waylandTimer) clearTimeout(waylandTimer);
  };
});

/** The accent colour can change in Windows while this window is open. */
async function refreshStatus() {
  const st = await api.status().catch(() => null);
  if (!st) return;
  status = st;
  syncTheme(settings, st);
}

function showSaveToast(message: string) {
  saveNotice = message;
  if (saveTimer) clearTimeout(saveTimer);
  saveTimer = setTimeout(() => {
    saveNotice = null;
    saveTimer = null;
  }, 1800);
}

function persist(mutate: (next: Settings) => void) {
  return persistQueue.enqueue(
    async () => {
      if (!settings) return;
      const candidate = cloneSettings($state.snapshot(settings));
      mutate(candidate);
      saving = true;
      error = null;
      try {
        const saved = await api.setSettings(candidate);
        hydrateFromSettings(saved);
        if (status?.hotkey === "native" && saved.hotkey !== status.activeHotkey) {
          status = await api.status().catch(() => status);
        }
        syncTheme(saved, status);
        showSaveToast(tr("Saved", "Сохранено"));
      } finally {
        saving = false;
      }
    },
    (e) => {
      error = String(e);
      if (settings && !capturingHotkey) {
        hotkeyDraft = settings.hotkey;
      }
    },
  );
}

const orderedEngines = $derived(settings ? orderEngines(engines, settings) : []);

const enabledIndexById = $derived.by(() => {
  const map = new Map<string, number>();
  if (!settings) return map;
  let idx = 1;
  for (const spec of orderedEngines) {
    if (!settings.disabledEngines.includes(spec.id)) {
      if (idx <= 9) map.set(spec.id, idx);
      idx += 1;
    }
  }
  return map;
});

const enabledEngineCount = $derived.by(() => {
  if (!settings) return 0;
  return orderedEngines.filter((e) => !settings?.disabledEngines.includes(e.id)).length;
});

const ocrDiag = $derived.by(() =>
  analyzeOcrLanguages(settings?.ocrLanguages ?? [], status?.ocrLanguages ?? []),
);

function isDrawerOnlyEngine(spec: EngineSpec): boolean {
  return spec.strategies.every((s) => s.type === "inject_file_input");
}

function describeEngine(spec: EngineSpec): string {
  if (isDrawerOnlyEngine(spec)) {
    return tr("Results panel only", "Только встроенная панель");
  }
  if (spec.strategies.some((s) => s.type === "native_post")) {
    return tr("Direct upload · panel and browser", "Прямая отправка · панель и браузер");
  }
  return tr("Web upload · panel and browser", "Веб-передача · панель и браузер");
}

/** What was set to the old interface language follows the new one. */
function changeLanguage(next: UiLanguage) {
  void persist((s) => {
    if (s.translateTarget === s.language) s.translateTarget = next;
    if (!s.ocrLanguages.some((tag) => primarySubtag(tag) === next)) {
      s.ocrLanguages = [next, ...s.ocrLanguages];
    }
    s.language = next;
  });
}

function toggleEngine(id: string) {
  void persist((s) => {
    const set = new Set(s.disabledEngines);
    if (set.has(id)) set.delete(id);
    else set.add(id);
    s.disabledEngines = [...set];
  });
}

function toggleBrowserOnly(id: string) {
  void persist((s) => {
    const set = new Set(s.browserOnlyEngines);
    if (set.has(id)) set.delete(id);
    else set.add(id);
    s.browserOnlyEngines = [...set];
  });
}

function moveEngine(id: string, delta: -1 | 1) {
  const order = orderedEngines.map((e) => e.id);
  const i = order.indexOf(id);
  const j = i + delta;
  if (i < 0 || j < 0 || j >= order.length) return;
  const a = order[i];
  const b = order[j];
  if (a === undefined || b === undefined) return;
  order[i] = b;
  order[j] = a;
  void persist((s) => {
    s.engineOrder = order;
  });
}

async function startHotkeyCapture() {
  if (capturingHotkey) {
    await cancelHotkeyCapture();
    return;
  }
  hotkeyHint = null;
  hotkeyPreview = tr("Press the keys…", "Нажмите клавиши…");
  capturingHotkey = true;
  await api.hotkeyPause();
  await tick();
  hotkeyInputEl?.focus();
}

async function cancelHotkeyCapture() {
  if (!capturingHotkey) return;
  capturingHotkey = false;
  hotkeyPreview = null;
  hotkeyHint = null;
  if (settings) {
    hotkeyDraft = settings.hotkey;
  }
  await api.hotkeyResume();
}

function onHotkeyKeydown(e: KeyboardEvent) {
  if (!capturingHotkey) return;
  e.preventDefault();
  e.stopPropagation();

  if (isEscapeKey(e)) {
    void cancelHotkeyCapture();
    return;
  }

  const parsed = formatHotkeyEvent(e);
  if (parsed.kind === "modifier-only") {
    hotkeyPreview = parsed.preview;
    hotkeyHint = null;
    return;
  }
  if (parsed.kind === "invalid") {
    hotkeyPreview = formatLiveModifiers(e);
    hotkeyHint = parsed.reason;
    return;
  }

  capturingHotkey = false;
  hotkeyPreview = null;
  hotkeyHint = null;
  hotkeyDraft = parsed.combo;
  void persist((s) => {
    s.hotkey = parsed.combo;
  }).finally(() => api.hotkeyResume());
}

function onHotkeyKeyup(e: KeyboardEvent) {
  if (!capturingHotkey) return;
  hotkeyPreview = formatLiveModifiers(e);
}

function commitHotkeyDraft() {
  if (capturingHotkey) return;
  const trimmed = hotkeyDraft.trim();
  if (!trimmed || !settings || trimmed === settings.hotkey) return;
  void persist((s) => {
    s.hotkey = trimmed;
  });
}

function commitOcrLanguages() {
  if (!settings) return;
  const parsed = parseLanguageList(ocrLanguagesText);
  if (parsed.length === 0) {
    ocrNotice = tr(
      "Enter at least one language code, for example: en, ru.",
      "Укажите хотя бы один код языка (например: ru, en).",
    );
    ocrLanguagesText = settings.ocrLanguages.join(", ");
    return;
  }
  ocrNotice = null;
  if (parsed.join(",") === settings.ocrLanguages.join(",")) return;
  void persist((s) => {
    s.ocrLanguages = parsed;
  });
}

async function refreshOcrLanguages() {
  checkingOcr = true;
  try {
    const langs = await api.availableOcrLanguages();
    if (status) {
      status = { ...status, ocrLanguages: langs };
    }
    showSaveToast(
      tr(`OCR languages found: ${langs.length}`, `Найдено языков OCR: ${langs.length}`),
    );
  } catch (e) {
    error = String(e);
  } finally {
    checkingOcr = false;
  }
}

async function copyInstallCmd() {
  try {
    await api.copyText(WINDOWS_RU_OCR_CMD);
    copiedCmd = true;
    if (cmdTimer) clearTimeout(cmdTimer);
    cmdTimer = setTimeout(() => {
      copiedCmd = false;
      cmdTimer = null;
    }, 1800);
  } catch (e) {
    error = String(e);
  }
}

async function copyWaylandCmd() {
  try {
    await api.copyText("lassofind capture");
    copiedWayland = true;
    if (waylandTimer) clearTimeout(waylandTimer);
    waylandTimer = setTimeout(() => {
      copiedWayland = false;
      waylandTimer = null;
    }, 1800);
  } catch (e) {
    error = String(e);
  }
}

async function resetDefaults() {
  resetDialog?.close();
  try {
    const defaults = await api.defaultSettings();
    await persist((s) => {
      Object.assign(s, defaults);
    });
  } catch (e) {
    error = String(e);
  }
}

function isRequestedTag(tag: string): boolean {
  const p = primarySubtag(tag);
  return (settings?.ocrLanguages ?? []).some((req) => primarySubtag(req) === p);
}
</script>

<div class="shell">
  <header class="topbar">
    <div class="brand">
      <div class="brand-mark" aria-hidden="true">
        <svg viewBox="0 0 20 20" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.6">
          <path d="M3 7V4.5A1.5 1.5 0 0 1 4.5 3H7M13 3h2.5A1.5 1.5 0 0 1 17 4.5V7M17 13v2.5a1.5 1.5 0 0 1-1.5 1.5H13M7 17H4.5A1.5 1.5 0 0 1 3 15.5V13" stroke-linecap="round" />
          <circle cx="9.5" cy="9.5" r="3" />
          <path d="m11.8 11.8 2.2 2.2" stroke-linecap="round" />
        </svg>
      </div>
      <div>
        <h1 class="type-subtitle">Lassofind</h1>
        {#if status}
          <p class="type-caption">
            v{status.version} · {status.session}{#if status.supportsMica} · Mica{/if}
          </p>
        {/if}
      </div>
    </div>
    <div class="topbar-actions">
      <span role="status">
        {#if saveNotice}<span class="save-pill">{saveNotice}</span>{/if}
      </span>
      <button
        class="fluent-btn-accent"
        type="button"
        disabled={loading}
        onclick={() => void api.triggerCapture()}
      >
        <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
          <rect x="2.5" y="2.5" width="11" height="11" rx="2" stroke-dasharray="3 2" />
        </svg>
        <span>{tr("Select an area", "Выделить область")}</span>
        {#if status?.activeHotkey}
          <kbd class="kbd-badge">{status.activeHotkey}</kbd>
        {/if}
      </button>
    </div>
  </header>

  <div class="scroll-region">
    <main class="content">
    {#if error}
      <div class="fluent-infobar" data-severity="error" role="alert">
        <span>{error}</span>
        <button class="fluent-icon-btn" type="button" aria-label={tr("Hide the error", "Скрыть ошибку")} onclick={() => (error = null)}>
          <svg viewBox="0 0 16 16" width="12" height="12" fill="none" stroke="currentColor" stroke-width="1.4" aria-hidden="true"><path d="M3 3l10 10M13 3L3 13" stroke-linecap="round" /></svg>
        </button>
      </div>
    {/if}

    {#if loading && !settings}
      <div class="loading-box">
        <div class="fluent-progress"><div class="fluent-progress-bar"></div></div>
        <p class="type-caption">{tr("Loading settings…", "Загрузка параметров…")}</p>
      </div>
    {:else if !settings}
      <div class="fluent-infobar" data-severity="warning">
        <span>{tr("Could not load the settings.", "Не удалось загрузить настройки приложения.")}</span>
        <button class="fluent-btn" type="button" onclick={() => void load()}>{tr("Retry", "Повторить")}</button>
      </div>
    {:else}
      <!-- Section 1: Capture & Appearance -->
      <section class="group">
        <h2 class="type-section group-title">{tr("Capture and appearance", "Захват и оформление")}</h2>

        <div class="settings-card">
          <div class="settings-card-main">
            <svg class="settings-card-icon" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
              <rect x="2.5" y="4.5" width="15" height="11" rx="2" />
              <path d="M5.5 8.5h2M9 8.5h2M12.5 8.5h2M6 12h8" stroke-linecap="round" />
            </svg>
            <div class="settings-card-text">
              <label class="type-body-strong" for="hotkey-input">{tr("Hotkey", "Горячая клавиша")}</label>
              <span class="type-caption">
                {#if status?.hotkey === "portal"}
                  {tr("The system manages this shortcut", "Сочетанием управляет система")}
                {:else if status?.hotkey === "external_only"}
                  {tr("Assign the command in the system settings", "Назначьте команду в настройках системы")}
                {:else if capturingHotkey}
                  {hotkeyPreview ?? tr("Press the keys…", "Нажмите клавиши…")} {tr("(Esc to cancel)", "(Esc — отмена)")}
                {:else}
                  {tr("Starts a selection from any app", "Вызов оверлея выделения из любого приложения")}
                {/if}
              </span>
              {#if hotkeyHint}
                <span class="inline-warn">{hotkeyHint}</span>
              {/if}
            </div>
          </div>
          <div class="settings-card-control">
            {#if status?.hotkey !== "native"}
              <input
                id="hotkey-input"
                class="fluent-input hotkey-input"
                readonly
                value={status?.activeHotkey ?? (status?.hotkeyError ? tr("Not assigned", "Не назначено") : tr("Waiting…", "Ожидание…"))}
              />
              {#if status?.hotkey === "portal"}
                <button
                  class="fluent-btn"
                  type="button"
                  disabled={!status.activeHotkey && !status.hotkeyError}
                  onclick={() => {
                    error = null;
                    void api.hotkeyConfigure().catch((e) => { error = String(e); });
                  }}
                >{tr("Configure", "Настроить")}</button>
              {/if}
            {:else}
              <input
                bind:this={hotkeyInputEl}
                id="hotkey-input"
                class="fluent-input hotkey-input"
                value={capturingHotkey ? (hotkeyPreview ?? tr("Press the keys…", "Нажмите клавиши…")) : hotkeyDraft}
                readonly={capturingHotkey}
                oninput={(e) => {
                  if (!capturingHotkey) hotkeyDraft = (e.currentTarget as HTMLInputElement).value;
                }}
                onkeydown={onHotkeyKeydown}
                onkeyup={onHotkeyKeyup}
                onblur={() => {
                  if (capturingHotkey) void cancelHotkeyCapture();
                  else commitHotkeyDraft();
                }}
              />
              <button
                class={capturingHotkey ? "fluent-btn-accent" : "fluent-btn"}
                type="button"
                onmousedown={(e) => e.preventDefault()}
                onclick={() => void startHotkeyCapture()}
              >
                {capturingHotkey ? tr("Cancel", "Отмена") : tr("Record", "Записать")}
              </button>
              {#if !capturingHotkey && hotkeyDraft.trim() !== settings.hotkey}
                <button
                  class="fluent-btn"
                  type="button"
                  disabled={saving}
                  onclick={commitHotkeyDraft}
                >
                  {tr("Apply", "Применить")}
                </button>
              {/if}
            {/if}
          </div>
        </div>

        {#if status?.hotkey === "external_only"}
          <div class="fluent-infobar" data-severity="info">
            <div>
              {status.hotkeyError ?? tr("The hotkey portal is not available.", "Портал горячих клавиш недоступен.")}
              {tr("In the system settings, bind a shortcut to the command", "В настройках системы привяжите команду")}
              <code>lassofind capture</code>.
            </div>
            <button class="fluent-btn" type="button" onclick={() => void copyWaylandCmd()}>
              {copiedWayland ? tr("Copied", "Скопировано") : tr("Copy", "Копировать")}
            </button>
          </div>
        {:else if status?.hotkeyError}
          <div class="fluent-infobar" data-severity="warning">
            <span>{status.hotkeyError}</span>
          </div>
        {/if}

        <div class="settings-card">
          <div class="settings-card-main">
            <svg class="settings-card-icon" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
              <circle cx="10" cy="10" r="6.8" />
              <path d="M3.2 10h13.6M10 3.2c2.2 2 3.2 4.2 3.2 6.8s-1 4.8-3.2 6.8c-2.2-2-3.2-4.2-3.2-6.8s1-4.8 3.2-6.8Z" />
            </svg>
            <div class="settings-card-text">
              <label class="type-body-strong" for="language-select">Language · Язык</label>
              <span class="type-caption">
                {tr("Also sets the default for OCR and translation", "Также язык по умолчанию для OCR и перевода")}
              </span>
            </div>
          </div>
          <div class="settings-card-control">
            <select
              id="language-select"
              class="fluent-select"
              value={settings.language}
              onchange={(e) => changeLanguage((e.currentTarget as HTMLSelectElement).value as UiLanguage)}
            >
              <option value="en">English</option>
              <option value="ru">Русский</option>
            </select>
          </div>
        </div>

        <div class="settings-card">
          <div class="settings-card-main">
            <svg class="settings-card-icon" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
              <circle cx="10" cy="10" r="6.5" />
              <path d="M10 3.5a6.5 6.5 0 0 0 0 13V3.5Z" fill="currentColor" stroke="none" />
            </svg>
            <div class="settings-card-text">
              <label class="type-body-strong" for="theme-select">{tr("Theme", "Тема оформления")}</label>
              <span class="type-caption">
                {status?.supportsMica
                  ? tr("Follows the Windows 11 theme and the Mica effect", "Синхронизируется с темой Windows 11 и эффектом Mica")
                  : tr("Follows the system theme", "Синхронизируется с темой системы")}
              </span>
            </div>
          </div>
          <div class="settings-card-control">
            <select
              id="theme-select"
              class="fluent-select"
              value={settings.theme}
              onchange={(e) => {
                const value = (e.currentTarget as HTMLSelectElement).value as ThemePreference;
                void persist((s) => {
                  s.theme = value;
                });
              }}
            >
              <option value="system">{tr("System", "Как в системе")}</option>
              <option value="dark">{tr("Dark", "Тёмная")}</option>
              <option value="light">{tr("Light", "Светлая")}</option>
            </select>
          </div>
        </div>

        <div class="settings-card">
          <div class="settings-card-main">
            <svg class="settings-card-icon" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
              <rect x="2.5" y="3.5" width="15" height="13" rx="2" />
              <path d="M11.5 3.5v13" />
            </svg>
            <div class="settings-card-text">
              <label class="type-body-strong" for="result-mode">{tr("Open results in", "Открывать результаты")}</label>
              <span class="type-caption">
                {tr("The results panel lets you switch engines without a new capture", "Встроенная панель позволяет переключать поисковики без повторного захвата")}
              </span>
            </div>
          </div>
          <div class="settings-card-control">
            <select
              id="result-mode"
              class="fluent-select"
              value={settings.resultMode}
              onchange={(e) => {
                const mode = (e.currentTarget as HTMLSelectElement).value as ResultMode;
                void persist((s) => {
                  s.resultMode = mode;
                });
              }}
            >
              <option value="drawer">{tr("Results panel", "Встроенная панель")}</option>
              <option value="browser">{tr("Default browser", "Браузер по умолчанию")}</option>
            </select>
          </div>
        </div>

        <div class="settings-card">
          <div class="settings-card-main">
            <svg class="settings-card-icon" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
              <path d="M10 2.8 4 5.2v4.3c0 3.7 2.5 6.8 6 7.7 3.5-.9 6-4 6-7.7V5.2l-6-2.4Z" />
            </svg>
            <div class="settings-card-text">
              <label class="type-body-strong" for="webview-profile">{tr("Results panel profile", "Профиль встроенной панели")}</label>
              <span class="type-caption">
                {tr("The shared profile keeps you signed in and shows fewer captchas; applies to new tabs", "Общий профиль хранит вход и меньше показывает капчу; применяется к новым вкладкам")}
              </span>
            </div>
          </div>
          <div class="settings-card-control">
            <select
              id="webview-profile"
              class="fluent-select"
              value={settings.webviewProfile}
              onchange={(e) => {
                const prof = (e.currentTarget as HTMLSelectElement).value as WebviewProfile;
                void persist((s) => {
                  s.webviewProfile = prof;
                });
              }}
            >
              <option value="persistent">{tr("Shared (fewer captchas)", "Общий (меньше капчи)")}</option>
              <option value="ephemeral">{tr("Private (no history)", "Одноразовый (без истории)")}</option>
            </select>
          </div>
        </div>
      </section>

      <!-- Section 2: Search Engines -->
      <section class="group">
        <div class="group-header">
          <h2 class="type-section group-title">{tr("Search engines", "Поисковики")}</h2>
          <span class="type-caption">{tr("The order sets keys 1–9 on the action bar", "Порядок задаёт клавиши 1–9 на панели действий")}</span>
        </div>

        {#if enabledEngineCount === 0}
          <div class="fluent-infobar" data-severity="warning">
            <span>{tr("All engines are off. The action bar will only offer Copy, OCR and Translate.", "Все поисковики отключены — на панели оверлея останутся только Копировать, OCR и Перевод.")}</span>
          </div>
        {/if}

        <div class="engine-list">
          {#each orderedEngines as spec, i (spec.id)}
            {const enabled = $derived(!settings.disabledEngines.includes(spec.id))}
            {const drawerOnly = $derived(isDrawerOnlyEngine(spec))}
            {const browserOnly = $derived(settings.browserOnlyEngines.includes(spec.id))}
            {const shortcutIdx = $derived(enabledIndexById.get(spec.id))}
            <div class={["engine-card", { disabled: !enabled }]}>
              <div class="engine-left">
                <label class="fluent-switch" aria-label={tr(`Enable ${spec.name}`, `Включить ${spec.name}`)}>
                  <input
                    type="checkbox"
                    role="switch"
                    checked={enabled}
                    onchange={() => toggleEngine(spec.id)}
                  />
                  <span class="fluent-switch-track"><span class="fluent-switch-thumb"></span></span>
                </label>

                <div class="engine-meta">
                  <div class="engine-title-row">
                    <span class="type-body-strong">{spec.name}</span>
                    {#if shortcutIdx !== undefined}
                      <kbd class="kbd-badge" title={tr(`Key ${shortcutIdx} in the overlay`, `Клавиша ${shortcutIdx} на оверлее`)}>
                        {shortcutIdx}
                      </kbd>
                    {/if}
                  </div>
                  <span class="type-caption">{describeEngine(spec)}</span>
                </div>
              </div>

              <div class="engine-actions">
                <button
                  type="button"
                  class={["browser-pill", { active: browserOnly && !drawerOnly }]}
                  aria-pressed={browserOnly && !drawerOnly}
                  disabled={drawerOnly || settings.resultMode === "browser"}
                  title={
                    drawerOnly
                      ? tr("This engine works only in the results panel", "Этот поисковик работает только во встроенной панели")
                      : settings.resultMode === "browser"
                        ? tr("Browser mode is already on for every engine", "Уже выбран режим браузера для всех поисковиков")
                        : tr("Always open this engine in the system browser", "Всегда открывать этот поисковик в системном браузере")
                  }
                  onclick={() => toggleBrowserOnly(spec.id)}
                >
                  {tr("In browser", "В браузер")}
                </button>
                <button
                  class="fluent-icon-btn"
                  type="button"
                  disabled={i === 0}
                  aria-label={tr(`Move ${spec.name} up`, `Поднять ${spec.name} выше`)}
                  title={tr("Move up", "Выше")}
                  onclick={() => moveEngine(spec.id, -1)}
                >
                  <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true">
                    <path d="M4 10l4-4 4 4" stroke-linecap="round" stroke-linejoin="round" />
                  </svg>
                </button>
                <button
                  class="fluent-icon-btn"
                  type="button"
                  disabled={i === orderedEngines.length - 1}
                  aria-label={tr(`Move ${spec.name} down`, `Опустить ${spec.name} ниже`)}
                  title={tr("Move down", "Ниже")}
                  onclick={() => moveEngine(spec.id, 1)}
                >
                  <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true">
                    <path d="M4 6l4 4 4-4" stroke-linecap="round" stroke-linejoin="round" />
                  </svg>
                </button>
              </div>
            </div>
          {/each}
        </div>
      </section>

      <!-- Section 3: OCR & Translation -->
      <section class="group">
        <h2 class="type-section group-title">{tr("Text recognition (OCR) and translation", "Распознавание текста (OCR) и перевод")}</h2>

        <div class="settings-card card-stack">
          <div class="card-top-row">
            <div class="settings-card-main">
              <svg class="settings-card-icon" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
                <path d="M4 5.5h12M10 5.5v9M6.5 14.5h7" stroke-linecap="round" />
              </svg>
              <div class="settings-card-text">
                <label class="type-body-strong" for="ocr-langs">{tr("OCR languages", "Языки OCR")}</label>
                <span class="type-caption">{tr("BCP 47 codes in order of priority, for example: en, ru", "Коды BCP-47 в порядке приоритета, например: ru, en")}</span>
              </div>
            </div>
            <div class="settings-card-control">
              <input
                id="ocr-langs"
                class="fluent-input langs-input"
                bind:value={ocrLanguagesText}
                placeholder="en, ru"
                onkeydown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    commitOcrLanguages();
                  }
                }}
                onblur={commitOcrLanguages}
              />
              <button
                class="fluent-btn"
                type="button"
                disabled={checkingOcr}
                onclick={() => void refreshOcrLanguages()}
              >
                {checkingOcr ? "…" : tr("Check", "Проверить")}
              </button>
            </div>
          </div>

          {#if ocrNotice}
            <div class="inline-warn">{ocrNotice}</div>
          {/if}

          <div class="ocr-chips-row">
            <span class="type-caption">
              {tr("Installed", "Установлено в системе")} ({status?.ocrEngines[0] ?? tr("OCR not found", "OCR не найден")}):
            </span>
            {#if (status?.ocrLanguages.length ?? 0) === 0}
              <span class="lang-chip missing">{tr("No OCR languages installed", "Нет установленных пакетов OCR")}</span>
            {:else}
              {#each status?.ocrLanguages ?? [] as tag (tag)}
                <span class={["lang-chip", { matched: isRequestedTag(tag) }]}>{tag}</span>
              {/each}
            {/if}
            {#each ocrDiag.missing as miss (miss)}
              <span class="lang-chip missing" title={tr("Not found in the system", "Не найден в системе")}>
                {miss} — {tr("missing", "отсутствует")}
              </span>
            {/each}
          </div>
        </div>

        {#if ocrDiag.russianMissing && status?.platform === "windows"}
          <div class="fluent-infobar" data-severity="warning">
            <div class="infobar-body">
              <strong>{tr("The Russian OCR package (ru-RU) is not installed in Windows", "Русский пакет OCR (ru-RU) не установлен в Windows")}</strong>
              <p class="type-caption">
                {tr("Open Windows Settings → Time & language → Language & region and turn on “Optical character recognition” for Russian, or install it with PowerShell.", "Откройте Параметры Windows → Время и язык → Язык и регион и включите «Оптическое распознавание символов» для русского языка, или установите его через PowerShell.")}
              </p>
              <code class="cmd-preview">{WINDOWS_RU_OCR_CMD}</code>
            </div>
            <div class="infobar-actions">
              <button
                class="fluent-btn-accent"
                type="button"
                onclick={() => void api.openLanguageSettings()}
              >
                {tr("Language settings", "Параметры языка")}
              </button>
              <button
                class="fluent-btn"
                type="button"
                onclick={() => void copyInstallCmd()}
              >
                {copiedCmd ? tr("Copied", "Скопировано") : tr("Copy the command", "Копировать команду")}
              </button>
            </div>
          </div>
        {/if}

        <div class="settings-card">
          <div class="settings-card-main">
            <svg class="settings-card-icon" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
              <rect x="6" y="5" width="9.5" height="11.5" rx="1.6" />
              <path d="M4.5 13V4.5A1.5 1.5 0 0 1 6 3h7" stroke-linecap="round" />
            </svg>
            <div class="settings-card-text">
              <span class="type-body-strong" id="copy-ocr-label">{tr("Copy recognised text automatically", "Автокопирование распознанного текста")}</span>
              <span class="type-caption">{tr("Put the text on the clipboard right after OCR", "Сразу помещать текст в буфер обмена после OCR")}</span>
            </div>
          </div>
          <div class="settings-card-control">
            <label class="fluent-switch">
              <input
                type="checkbox"
                role="switch"
                aria-labelledby="copy-ocr-label"
                checked={settings.copyOcrText}
                onchange={(e) => {
                  const checked = (e.currentTarget as HTMLInputElement).checked;
                  void persist((s) => {
                    s.copyOcrText = checked;
                  });
                }}
              />
              <span class="fluent-switch-track"><span class="fluent-switch-thumb"></span></span>
            </label>
          </div>
        </div>

        <div class="settings-card">
          <div class="settings-card-main">
            <svg class="settings-card-icon" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
              <path d="M3.5 5.5h8M7.5 3.5v2M5 5.5c.6 3 2.5 5.2 5.2 6.4M9.5 5.5c-.5 2.4-2 4.6-4.5 6" stroke-linecap="round" />
              <path d="m11.5 16 2.8-6.5L17 16M12.3 14h3.9" stroke-linecap="round" stroke-linejoin="round" />
            </svg>
            <div class="settings-card-text">
              <span class="type-body-strong">{tr("Translator and target language", "Переводчик и язык перевода")}</span>
              <span class="type-caption">{tr("The service opened by “Translate”", "Сервис, открываемый при выборе «Перевести»")}</span>
            </div>
          </div>
          <div class="settings-card-control">
            <select
              aria-label={tr("Translation service", "Сервис перевода")}
              class="fluent-select"
              value={settings.translateProvider}
              onchange={(e) => {
                const provider = (e.currentTarget as HTMLSelectElement).value as TranslateProvider;
                void persist((s) => {
                  s.translateProvider = provider;
                });
              }}
            >
              <option value="yandex">{tr("Yandex Translate", "Яндекс Переводчик")}</option>
              <option value="google">{tr("Google Translate", "Google Переводчик")}</option>
              <option value="deepl">DeepL</option>
            </select>
            <select
              aria-label={tr("Target language", "Язык перевода")}
              class="fluent-select"
              value={settings.translateTarget}
              onchange={(e) => {
                const target = (e.currentTarget as HTMLSelectElement).value;
                void persist((s) => {
                  s.translateTarget = target;
                });
              }}
            >
              {#each targetLangs as lang (lang.code)}
                <option value={lang.code}>{lang.label}</option>
              {/each}
              {#if !targetLangs.some((l) => l.code === settings?.translateTarget)}
                <option value={settings.translateTarget}>{settings.translateTarget}</option>
              {/if}
            </select>
          </div>
        </div>
      </section>

      <!-- Section 4: System -->
      <section class="group">
        <h2 class="type-section group-title">{tr("System", "Система")}</h2>

        <div class="settings-card">
          <div class="settings-card-main">
            <svg class="settings-card-icon" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
              <path d="M10 3v6.5M6.2 5.4a6 6 0 1 0 7.6 0" stroke-linecap="round" />
            </svg>
            <div class="settings-card-text">
              <span class="type-body-strong" id="autostart-label">{tr("Start with the system", "Запуск вместе с системой")}</span>
              <span class="type-caption">{tr("Starts in the tray without opening this window", "Фоновый старт в трее без показа окна настроек")}</span>
            </div>
          </div>
          <div class="settings-card-control">
            <label class="fluent-switch">
              <input
                type="checkbox"
                role="switch"
                aria-labelledby="autostart-label"
                checked={settings.launchAtLogin}
                onchange={(e) => {
                  const checked = (e.currentTarget as HTMLInputElement).checked;
                  void persist((s) => {
                    s.launchAtLogin = checked;
                  });
                }}
              />
              <span class="fluent-switch-track"><span class="fluent-switch-thumb"></span></span>
            </label>
          </div>
        </div>

        <footer class="footer">
          <span class="type-caption">
            {tr("Closing the window keeps the app in the tray. Captured frames stay in memory only.", "Закрытие окна сворачивает приложение в трей. Буферы снимка хранятся только в RAM.")}
          </span>
          <button
            class="fluent-btn-subtle"
            type="button"
            disabled={saving}
            onclick={() => resetDialog?.showModal()}
          >
            {tr("Reset to defaults", "Сбросить по умолчанию")}
          </button>
        </footer>
      </section>
    {/if}
    </main>
  </div>
</div>

<dialog bind:this={resetDialog} class="fluent-dialog" aria-labelledby="reset-title">
  <div class="fluent-dialog-body">
    <h2 id="reset-title" class="type-subtitle">{tr("Reset all settings?", "Сбросить все настройки?")}</h2>
    <p class="type-body">
      {tr("The hotkey, engine order, OCR languages, autostart and everything else will return to the defaults. This cannot be undone.", "Горячая клавиша, порядок поисковиков, языки OCR, автозапуск и остальные параметры вернутся к исходным. Отменить это нельзя.")}
    </p>
  </div>
  <div class="fluent-dialog-actions">
    <button class="fluent-btn" type="button" onclick={() => void resetDefaults()}>{tr("Reset", "Сбросить")}</button>
    <!-- svelte-ignore a11y_autofocus -->
    <button class="fluent-btn-accent" type="button" autofocus onclick={() => resetDialog?.close()}>
      {tr("Cancel", "Отмена")}
    </button>
  </div>
</dialog>

<style>
  :global(html),
  :global(body) {
    height: 100%;
    overflow: hidden;
  }

  .shell {
    height: 100vh;
    overflow: hidden;
    background: var(--bg-mica-tint);
    display: flex;
    flex-direction: column;
  }

  :root[data-material="solid"] .shell {
    background: var(--bg-solid);
  }

  .topbar {
    position: relative;
    flex-shrink: 0;
    z-index: 10;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    padding: 14px 24px;
    border-bottom: 1px solid var(--divider);
    background: var(--layer-fill);
  }

  :root[data-material="solid"] .topbar {
    background: var(--bg-solid);
  }

  .scroll-region {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
  }

  .brand {
    display: flex;
    align-items: center;
    gap: 12px;
  }

  .brand-mark {
    width: 34px;
    height: 34px;
    border-radius: var(--radius-md);
    display: grid;
    place-items: center;
    background: var(--accent);
    color: var(--text-on-accent);
  }

  .brand p {
    margin: 0;
  }

  .topbar-actions {
    display: flex;
    align-items: center;
    gap: 10px;
  }

  .save-pill {
    font-size: 12px;
    line-height: 16px;
    padding: 4px 10px;
    border-radius: var(--radius-pill);
    background: var(--success-bg);
    border: 1px solid var(--success-border);
    color: var(--success-fg);
  }

  .content {
    width: 100%;
    max-width: 720px;
    margin: 0 auto;
    padding: 18px 24px 28px;
    display: flex;
    flex-direction: column;
    gap: 20px;
  }

  .loading-box {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 16px 0;
  }

  .group {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .group-header {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
  }

  .group-title {
    padding-left: 2px;
  }

  .hotkey-input {
    width: 176px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .langs-input {
    width: 140px;
  }

  .card-stack {
    flex-direction: column;
    align-items: stretch;
    gap: 10px;
  }

  .card-top-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    flex-wrap: wrap;
  }

  .ocr-chips-row {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px;
    padding-left: 32px;
  }

  .lang-chip {
    display: inline-flex;
    align-items: center;
    padding: 2px 8px;
    border-radius: var(--radius-pill);
    font-size: 12px;
    line-height: 16px;
    background: var(--control-bg);
    border: 1px solid var(--stroke-control);
    color: var(--fg-secondary);
  }

  .lang-chip.matched {
    background: var(--success-bg);
    border-color: var(--success-border);
    color: var(--success-fg);
  }

  .lang-chip.missing {
    background: var(--warn-bg);
    border-color: var(--warn-border);
    color: var(--warn-fg);
  }

  .inline-warn {
    font-size: 12px;
    line-height: 16px;
    color: var(--warn-fg);
    padding-left: 32px;
  }

  .settings-card-text .inline-warn {
    padding-left: 0;
    margin-top: 2px;
  }

  .infobar-body {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
  }

  .infobar-body p {
    margin: 0;
  }

  .infobar-actions {
    display: flex;
    flex-direction: column;
    gap: 6px;
    flex-shrink: 0;
  }

  .cmd-preview {
    display: block;
    font-family: var(--font-mono);
    font-size: 12px;
    line-height: 16px;
    padding: 5px 8px;
    border-radius: var(--radius-sm);
    background: var(--control-bg);
    border: 1px solid var(--stroke-control);
    overflow-x: auto;
    user-select: all;
  }

  .engine-list {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .engine-card {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    min-height: 68px;
    padding: 12px 16px;
    border-radius: var(--radius-sm);
    background: var(--card-bg);
    border: 1px solid var(--stroke-card);
    transition:
      background-color 120ms var(--ease-fluent);
  }

  .engine-card:hover {
    background: var(--card-bg-hover);
  }

  /* The switch shows the state; dimming the card made its text unreadable. */
  .engine-card.disabled .type-body-strong {
    color: var(--fg-secondary);
  }

  .engine-left {
    display: flex;
    align-items: center;
    gap: 12px;
    min-width: 0;
  }

  .engine-meta {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }

  .engine-title-row {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .engine-actions {
    display: flex;
    align-items: center;
    gap: 4px;
    flex-shrink: 0;
  }

  .browser-pill {
    font-family: inherit;
    font-size: 12px;
    line-height: 16px;
    min-height: 32px;
    padding: 4px 11px;
    border-radius: var(--radius-sm);
    background: var(--control-bg);
    border: 1px solid var(--stroke-control);
    color: var(--fg-secondary);
    margin-right: 4px;
    transition:
      background-color 120ms var(--ease-fluent),
      border-color 120ms var(--ease-fluent),
      color 120ms var(--ease-fluent);
  }

  .browser-pill:hover:not(:disabled) {
    background: var(--control-bg-hover);
    color: var(--fg-primary);
  }

  .browser-pill.active {
    background: var(--info-bg);
    border-color: var(--info-border);
    color: var(--info-fg);
  }

  .browser-pill:disabled {
    opacity: 0.4;
  }

  @media (forced-colors: active) {
    .browser-pill.active {
      forced-color-adjust: none;
      background: Highlight;
      color: HighlightText;
    }
  }

  .footer {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding-top: 8px;
    border-top: 1px solid var(--divider);
    flex-wrap: wrap;
  }
</style>
