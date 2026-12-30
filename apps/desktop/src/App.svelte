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
import appIcon from "../src-tauri/icons/128x128.png";
import { type AppStatus, api } from "./lib/api";
import EngineIcon from "./lib/EngineIcon.svelte";
import { moveEngineTo, orderEngines } from "./lib/engines";
import { formatHotkeyEvent, formatLiveModifiers, isEscapeKey } from "./lib/hotkey";
import { tr } from "./lib/i18n.svelte";
import {
  analyzeOcrLanguages,
  parseLanguageList,
  primarySubtag,
  tesseractInstallCommands,
  WINDOWS_RU_OCR_CMD,
} from "./lib/ocr-diagnostics";
import { cloneSettings, createPersistQueue } from "./lib/settings-queue";
import { applyTheme } from "./lib/theme";

const sections = $derived([
  { id: "general", name: tr("General", "Общие") },
  { id: "search", name: tr("Search", "Поиск") },
  { id: "text", name: tr("Text", "Текст") },
  { id: "appearance", name: tr("Interface", "Интерфейс") },
  { id: "about", name: tr("About", "О программе") },
]);
let section = $state("general");
let scrollRegion: HTMLElement;
let showGuide = $state(true);
const guideKey = "lassofind.guide.dismissed";

function dismissGuide() {
  showGuide = false;
  try {
    localStorage.setItem(guideKey, "1");
  } catch {
    // The guide can still be dismissed for this session.
  }
}

async function startCapture() {
  try {
    await api.triggerCapture();
    if (showGuide) dismissGuide();
  } catch (e) {
    error = String(e);
  }
}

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
let copiedCmd = $state<string | null>(null);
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
  try {
    showGuide = !localStorage.getItem(guideKey);
  } catch {
    // Some webviews disable local storage.
  }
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
const linuxOcrCommands = $derived(
  status?.platform === "linux"
    ? tesseractInstallCommands(ocrDiag.missing, status.ocrEngines.length > 0)
    : [],
);

function isDrawerOnlyEngine(spec: EngineSpec): boolean {
  return spec.strategies.every((s) => s.type === "inject_file_input");
}

function describeEngine(spec: EngineSpec): string {
  if (isDrawerOnlyEngine(spec)) return tr("Results panel only", "Только в панели");
  return settings?.resultMode === "browser" || settings?.browserOnlyEngines.includes(spec.id)
    ? tr("Default browser", "Браузер по умолчанию")
    : tr("Results panel", "Встроенная панель");
}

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

let drag = $state<{ id: string; pointer: number; target: number } | null>(null);

function moveEngine(id: string, index: number) {
  void persist((s) => {
    const order = orderEngines(engines, s).map((engine) => engine.id);
    s.engineOrder = moveEngineTo(order, id, index);
  });
}

function startDrag(e: PointerEvent, id: string, index: number) {
  if (drag || e.button !== 0 || !e.isPrimary) return;
  (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  drag = { id, pointer: e.pointerId, target: index };
}

function trackDrag(e: PointerEvent) {
  if (!drag || e.pointerId !== drag.pointer) return;
  const list = (e.currentTarget as HTMLElement).closest(".engine-list");
  if (!list) return;
  const bounds = scrollRegion.getBoundingClientRect();
  if (e.type === "pointermove") {
    if (e.clientY < bounds.top + 24) scrollRegion.scrollTop -= 12;
    if (e.clientY > bounds.bottom - 24) scrollRegion.scrollTop += 12;
  }
  const row = document.elementFromPoint(e.clientX, e.clientY)?.closest("[data-index]");
  drag.target = row && list.contains(row) ? Number(row.getAttribute("data-index")) : -1;
}

function endDrag(e: PointerEvent) {
  if (!drag || drag.pointer !== e.pointerId) return;
  trackDrag(e);
  if (drag.target >= 0 && orderedEngines[drag.target]?.id !== drag.id) {
    moveEngine(drag.id, drag.target);
  }
  drag = null;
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

async function copyInstallCmd(command: string) {
  try {
    await api.copyText(command);
    copiedCmd = command;
    if (cmdTimer) clearTimeout(cmdTimer);
    cmdTimer = setTimeout(() => {
      copiedCmd = null;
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
      <img src={appIcon} width="36" height="36" alt="" />
      <h1 class="type-subtitle">Lassofind</h1>
    </div>
    <div class="topbar-actions">
      <span role="status">
        {#if saveNotice}<span class="save-pill">{saveNotice}</span>{/if}
      </span>
      <button
        class="fluent-btn-accent"
        type="button"
        disabled={loading}
        onclick={() => void startCapture()}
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

  <nav aria-label={tr("Settings", "Настройки")}>
    {#each sections as item (item.id)}
      <button type="button" aria-current={section === item.id ? "page" : undefined}
        onclick={() => {
          section = item.id;
          drag = null;
          scrollRegion.scrollTop = 0;
        }}>{item.name}</button>
    {/each}
  </nav>

  <div class="scroll-region" bind:this={scrollRegion}>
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
      {#if section === "general"}
      {#if showGuide}
        <section class="guide welcome">
          <button type="button" class="fluent-icon-btn" aria-label={tr("Dismiss guide", "Скрыть подсказку")} onclick={dismissGuide}>×</button>
          <h2 class="type-section">{tr("Try your first search", "Попробуйте поиск по картинке")}</h2>
          <p>{tr("Drag around an object, then pick a search engine. Hold Shift to trace the outline.", "Выделите объект рамкой и выберите поисковик. Чтобы обвести контур, удерживайте Shift.")}</p>
          <button type="button" class="fluent-btn" onclick={() => void startCapture()}>{tr("Try it now", "Попробовать")}</button>
        </section>
      {/if}
      <section class="group">
        <h2 class="type-section group-title">{tr("Capture and startup", "Захват и запуск")}</h2>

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
                  {tr("Starts a selection from any app", "Начать выделение в любом приложении")}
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
              <path d="M10 3v6.5M6.2 5.4a6 6 0 1 0 7.6 0" stroke-linecap="round" />
            </svg>
            <div class="settings-card-text">
              <span class="type-body-strong" id="autostart-label">{tr("Start with the system", "Запуск вместе с системой")}</span>
              <span class="type-caption">{tr("Starts in the tray without opening this window", "Окно настроек при запуске не откроется")}</span>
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

      </section>
      {:else if section === "appearance"}
      <section class="group">
        <h2 class="type-section group-title">{tr("Language and theme", "Язык и тема")}</h2>
        <div class="settings-card">
          <div class="settings-card-main">
            <svg class="settings-card-icon" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
              <circle cx="10" cy="10" r="6.8" />
              <path d="M3.2 10h13.6M10 3.2c2.2 2 3.2 4.2 3.2 6.8s-1 4.8-3.2 6.8c-2.2-2-3.2-4.2-3.2-6.8s1-4.8 3.2-6.8Z" />
            </svg>
            <div class="settings-card-text">
              <label class="type-body-strong" for="language-select">Language · Язык</label>
              <span class="type-caption">
                {tr("Also affects text recognition and translation", "Влияет на языки распознавания и перевода")}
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

      </section>
      {:else if section === "search"}
      <section class="group">
        <h2 class="type-section group-title">{tr("Results", "Результаты")}</h2>
        <div class="settings-card">
          <div class="settings-card-main">
            <svg class="settings-card-icon" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
              <rect x="2.5" y="3.5" width="15" height="13" rx="2" />
              <path d="M11.5 3.5v13" />
            </svg>
            <div class="settings-card-text">
              <label class="type-body-strong" for="result-mode">{tr("Open results in", "Открывать результаты")}</label>
              <span class="type-caption">
                {tr("Try another engine in the panel without selecting the image again", "В панели можно сменить поисковик без повторного выделения")}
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
                {tr("A shared profile keeps you signed in. Changes apply to new tabs.", "Общий профиль сохраняет авторизацию. Изменения действуют для новых вкладок.")}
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
              <option value="persistent">{tr("Shared", "Общий")}</option>
              <option value="ephemeral">{tr("Private (no history)", "Приватный (без истории)")}</option>
            </select>
          </div>
        </div>
      </section>

      <section class="group">
        <div class="group-header">
          <h2 class="type-section group-title">{tr("Search engines", "Поисковики")}</h2>
          <span class="type-caption">{tr("Drag to reorder. Enter uses the first enabled engine.", "Перетащите строки, чтобы изменить порядок. Enter — первый включённый поисковик.")}</span>
        </div>

        {#if enabledEngineCount === 0}
          <div class="fluent-infobar" data-severity="warning">
            <span>{tr("All engines are off. The action bar will only offer Copy, OCR and Translate.", "Все поисковики отключены. На панели останутся «Копировать», OCR и «Перевести».")}</span>
          </div>
        {/if}

        <div class="engine-list">
          {#each orderedEngines as spec, i (spec.id)}
            {const enabled = $derived(!settings.disabledEngines.includes(spec.id))}
            {const drawerOnly = $derived(isDrawerOnlyEngine(spec))}
            {const browserOnly = $derived(settings.browserOnlyEngines.includes(spec.id))}
            {const shortcutIdx = $derived(enabledIndexById.get(spec.id))}
            <div
              class={[
                "engine-card",
                {
                  disabled: !enabled,
                  dragging: drag?.id === spec.id,
                  "drop-target": drag?.target === i && drag.id !== spec.id,
                },
              ]}
              data-index={i}
            >
              <div class="engine-left">
                <button class="fluent-icon-btn grip" type="button"
                  aria-label={tr(`Reorder ${spec.name} with the arrow keys`, `Переместить ${spec.name} стрелками`)}
                  title={tr("Drag or use ↑ and ↓", "Перетащите или используйте ↑ и ↓")}
                  onpointerdown={(e) => startDrag(e, spec.id, i)}
                  onpointermove={trackDrag}
                  onpointerup={endDrag}
                  onpointercancel={() => (drag = null)}
                  onlostpointercapture={() => (drag = null)}
                  onkeydown={(e) => {
                    if (e.key === "Escape") drag = null;
                    if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
                    e.preventDefault();
                    const index = i + (e.key === "ArrowUp" ? -1 : 1);
                    if (index >= 0 && index < orderedEngines.length) moveEngine(spec.id, index);
                  }}>
                  <svg width="12" height="20" fill="currentColor" aria-hidden="true">
                    {#each [4, 10, 16] as y}<circle cx="3" cy={y} r="1.4"/><circle cx="9" cy={y} r="1.4"/>{/each}
                  </svg>
                </button>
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
                    <EngineIcon id={spec.id} />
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
                        ? tr("The browser is already the default", "Браузер уже выбран по умолчанию")
                        : tr("Always open this engine in the system browser", "Всегда открывать этот поисковик в системном браузере")
                  }
                  onclick={() => toggleBrowserOnly(spec.id)}
                >
                  {tr("In browser", "В браузере")}
                </button>
                <button
                  class="fluent-icon-btn"
                  type="button"
                  disabled={i === 0}
                  aria-label={tr(`Move ${spec.name} up`, `Переместить ${spec.name} вверх`)}
                  title={tr("Move up", "Выше")}
                  onclick={() => moveEngine(spec.id, i - 1)}
                >
                  <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true">
                    <path d="M4 10l4-4 4 4" stroke-linecap="round" stroke-linejoin="round" />
                  </svg>
                </button>
                <button
                  class="fluent-icon-btn"
                  type="button"
                  disabled={i === orderedEngines.length - 1}
                  aria-label={tr(`Move ${spec.name} down`, `Переместить ${spec.name} вниз`)}
                  title={tr("Move down", "Ниже")}
                  onclick={() => moveEngine(spec.id, i + 1)}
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

      {:else if section === "text"}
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
                <span class="type-caption">{tr("Enter language codes in priority order, e.g. en, ru", "Укажите коды языков в порядке приоритета, например ru, en")}</span>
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
                onclick={() => void copyInstallCmd(WINDOWS_RU_OCR_CMD)}
              >
                {copiedCmd ? tr("Copied", "Скопировано") : tr("Copy the command", "Копировать команду")}
              </button>
            </div>
          </div>
        {/if}

        {#if linuxOcrCommands.length > 0}
          <div class="fluent-infobar" data-severity="warning">
            <div class="infobar-body">
              <strong>
                {status?.ocrEngines.length
                  ? tr("Some OCR languages are not installed", "Установлены не все языки OCR")
                  : tr("Text recognition needs Tesseract", "Для распознавания текста нужен Tesseract")}
              </strong>
              <p class="type-caption">
                {tr("Run the command for your system in a terminal, then return to this window.", "Выполните в терминале команду для своей системы и вернитесь в это окно.")}
              </p>
              {#each linuxOcrCommands as { distro, command } (distro)}
                <span class="type-caption">{distro}</span>
                <div class="cmd-row">
                  <code class="cmd-preview">{command}</code>
                  <button
                    class="fluent-btn"
                    type="button"
                    aria-label={tr(`Copy the command for ${distro}`, `Копировать команду для ${distro}`)}
                    onclick={() => void copyInstallCmd(command)}
                  >
                    {copiedCmd === command ? tr("Copied", "Скопировано") : tr("Copy", "Копировать")}
                  </button>
                </div>
              {/each}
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
              <span class="type-body-strong" id="copy-ocr-label">{tr("Copy recognised text automatically", "Копировать распознанный текст автоматически")}</span>
              <span class="type-caption">{tr("This also copies the original text when you translate a selection", "При переводе выделенной области исходный текст тоже попадёт в буфер обмена")}</span>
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
              <span class="type-body-strong">{tr("Translator and target language", "Сервис и язык перевода")}</span>
              <span class="type-caption">{tr("Translations open in your browser", "Перевод откроется в браузере")}</span>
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

      {:else}
      <section class="group">
        <h2 class="type-section group-title">Lassofind v{status?.version} · {status?.session}</h2>
        <p class="type-caption">{tr("Image search, offline text recognition and translation. No account or telemetry.", "Поиск по картинке, распознавание текста без интернета и перевод. Без регистрации и телеметрии.")}</p>
        <div class="guide">
          <h3 class="type-section">{tr("Selection shortcuts", "Клавиши выделения")}</h3>
          {#each [
            ["Enter", tr("Run the highlighted action", "Выполнить основное действие")],
            ["L", tr("Switch between rectangle and lasso", "Переключиться между рамкой и обводкой")],
            ["C", tr("Copy the image", "Скопировать изображение")],
            ["T", tr("Recognise text offline", "Распознать текст без интернета")],
            ["R", tr("Translate text", "Перевести текст")],
            ["Esc", tr("Cancel", "Отменить выделение")],
          ] as shortcut}
            <div class="shortcut"><kbd class="kbd-badge">{shortcut[0]}</kbd> {shortcut[1]}</div>
          {/each}
        </div>
        <footer class="footer">
          <span class="type-caption">
            {tr("Lassofind stays in the tray when you close this window.", "После закрытия окна Lassofind продолжит работать в трее.")}
          </span>
          <button
            class="fluent-btn-subtle"
            type="button"
            disabled={saving}
            onclick={() => resetDialog?.showModal()}
          >
            {tr("Reset to defaults", "Сбросить настройки")}
          </button>
        </footer>
      </section>
      {/if}
    {/if}
    </main>
  </div>
</div>

<dialog bind:this={resetDialog} class="fluent-dialog" aria-labelledby="reset-title">
  <div class="fluent-dialog-body">
    <h2 id="reset-title" class="type-subtitle">{tr("Reset all settings?", "Сбросить все настройки?")}</h2>
    <p class="type-body">
      {tr("This restores the original settings, including your shortcut and search engine order. You can’t undo this.", "Все параметры, включая сочетание клавиш и порядок поисковиков, вернутся к исходным значениям. Отменить сброс нельзя.")}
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

  nav {
    display: flex;
    gap: clamp(4px, 2vw, 22px);
    padding: 0 clamp(12px, 3vw, 24px);
    border-bottom: 1px solid var(--divider);
    overflow-x: auto;
    flex-shrink: 0;
  }

  nav button {
    background: transparent;
    border: 0;
    border-bottom: 3px solid transparent;
    color: var(--fg-secondary);
    padding: 10px 4px;
    font: inherit;
    white-space: nowrap;
  }

  nav button:hover, nav button[aria-current] {
    color: var(--fg-primary);
  }

  nav button[aria-current] {
    border-color: var(--accent);
  }

  nav button:focus-visible {
    outline-offset: -3px;
  }

  .guide {
    padding: 16px;
    border-radius: var(--radius-md);
    background: var(--card-bg);
    border: 1px solid var(--stroke-card);
  }

  .welcome {
    background: var(--info-bg);
    border-color: var(--info-border);
  }

  .welcome .fluent-icon-btn {
    float: right;
    margin: -8px;
    font-size: 20px;
  }

  .guide p {
    margin: 4px 24px 12px 0;
    color: var(--fg-secondary);
  }

  .shortcut {
    display: grid;
    grid-template-columns: 56px 1fr;
    align-items: center;
    gap: 12px;
    margin-top: 10px;
  }

  .grip {
    width: 20px;
    touch-action: none;
    cursor: grab;
  }

  .engine-card.dragging {
    opacity: 0.65;
  }

  .engine-card.drop-target {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
    background: var(--info-bg);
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

  .cmd-row {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .cmd-row .cmd-preview {
    flex: 1;
    min-width: 0;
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

  @media (max-width: 580px) {
    .content, .topbar { padding-inline: 12px; }
    .topbar .kbd-badge { display: none; }
    .topbar-actions, .engine-left { gap: 6px; }
    .engine-card { padding: 10px 8px; gap: 4px; }
    .settings-card-control, .fluent-infobar { flex-wrap: wrap; max-width: 100%; }
    .hotkey-input { width: 140px; }
  }

  @media (forced-colors: active) {
    nav button[aria-current] { border-color: Highlight; }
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
