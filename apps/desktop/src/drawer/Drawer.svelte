<script lang="ts">
import { listen } from "@tauri-apps/api/event";
import { onMount } from "svelte";
import type { ActionKind, DrawerState, DrawerTab, EngineSpec, Settings } from "$contracts";
import { type AccentStatus, api } from "../lib/api";
import { enabledEngines, repeatableCapture } from "../lib/engines";
import { resolveKeyCode } from "../lib/hotkey";
import { tr } from "../lib/i18n.svelte";
import { cloneSettings } from "../lib/settings-queue";
import { applyTheme } from "../lib/theme";

let drawer = $state<DrawerState>({ tabs: [], active: null, lastCaptureId: null });
let settings = $state<Settings | null>(null);
let status = $state<AccentStatus | null>(null);
let engines = $state<EngineSpec[]>([]);
let pickerOpen = $state(false);
let chromeH = $state(78);
let zoom = $state(1);

let editableText = $state("");
let lastSyncedOcrKey = "";
let copied = $state(false);
let actionError = $state<string | null>(null);
let tabsEl = $state<HTMLDivElement | null>(null);

let imageCopied = $state(false);
let imageCopyTimer: ReturnType<typeof setTimeout> | null = null;
let copyTimer: ReturnType<typeof setTimeout> | null = null;

const activeTab = $derived<DrawerTab | undefined>(drawer.tabs.find((t) => t.id === drawer.active));

/** Text tab with a result; the error tab has the same content type. */
const ocrTab = $derived(
  drawer.tabs.find((t) => t.content.type === "text" && t.status.state !== "error"),
);

/** The capture behind the active tab, or null when it is no longer kept. */
const repeatId = $derived(repeatableCapture(drawer));
const pickerEngines = $derived(settings ? enabledEngines(engines, settings) : []);

const activeIsEngineView = $derived(
  activeTab?.content.type === "engine" && activeTab.status.state !== "error",
);

const activeHost = $derived.by(() => {
  const raw = activeTab?.url;
  if (!raw) return "";
  try {
    const parsed = new URL(raw);
    return parsed.protocol === "http:" || parsed.protocol === "https:" ? parsed.hostname : "";
  } catch {
    return "";
  }
});

const textStats = $derived.by(() => {
  const trimmed = editableText.trim();
  const words = trimmed ? trimmed.split(/\s+/).length : 0;
  return { chars: editableText.length, words };
});

$effect(() => {
  // Edits survive switching tabs, but not closing the result or a new capture.
  if (ocrTab?.content.type === "text") {
    const sig = `${ocrTab.captureId}:${ocrTab.content.engine}:${ocrTab.content.text}`;
    if (sig !== lastSyncedOcrKey) {
      lastSyncedOcrKey = sig;
      editableText = ocrTab.content.text;
    }
  } else {
    lastSyncedOcrKey = "";
    editableText = "";
  }
});

$effect(() => {
  if (repeatId === null) {
    pickerOpen = false;
  }
});

$effect(() => {
  if (activeIsEngineView && chromeH > 0) {
    void api.drawerSetChromeHeight(Math.max(40, Math.round(chromeH)));
  }
});

async function selectTab(id: string) {
  actionError = null;
  await api.drawerSelectTab(id);
}

/** WinUI TabView keys: arrows, Home and End move between tabs, Delete closes. */
async function onTabKeyDown(e: KeyboardEvent, id: string) {
  if (e.altKey || e.ctrlKey || e.metaKey) return;
  const i = drawer.tabs.findIndex((t) => t.id === id);
  const last = drawer.tabs.length - 1;
  const target = {
    ArrowRight: i === last ? 0 : i + 1,
    ArrowLeft: i === 0 ? last : i - 1,
    Home: 0,
    End: last,
  }[e.key];
  if (target !== undefined) {
    e.preventDefault();
    const next = drawer.tabs[target];
    if (!next) return;
    tabsEl?.querySelectorAll<HTMLElement>("[role=tab]")[target]?.focus();
    await selectTab(next.id);
  } else if (e.key === "Enter" || e.key === " ") {
    e.preventDefault();
    await selectTab(id);
  } else if (e.key === "Delete") {
    e.preventDefault();
    await closeTab(id);
  }
}

async function closeTab(id: string, ev?: MouseEvent) {
  ev?.stopPropagation();
  actionError = null;
  await api.drawerCloseTab(id);
}

async function nav(action: "back" | "forward" | "reload") {
  actionError = null;
  await api.drawerNav(action);
}

async function openExternal(id?: string) {
  actionError = null;
  await api.drawerOpenExternal(id ?? "");
}

async function hideDrawer() {
  pickerOpen = false;
  await api.drawerHide();
}

async function runOnLastCapture(action: ActionKind) {
  actionError = null;
  pickerOpen = false;
  if (repeatId === null) return;
  try {
    await api.drawerRunAction(action, repeatId);
  } catch (e) {
    actionError = String(e);
  }
}

/** The button itself confirms the copy, so the menu stays open meanwhile. */
async function copyImage() {
  actionError = null;
  if (repeatId === null) return;
  try {
    await api.drawerRunAction({ kind: "copy_image" }, repeatId);
    imageCopied = true;
    if (imageCopyTimer) clearTimeout(imageCopyTimer);
    imageCopyTimer = setTimeout(() => {
      imageCopied = false;
      imageCopyTimer = null;
      pickerOpen = false;
    }, 1600);
  } catch (e) {
    actionError = String(e);
  }
}

async function alwaysOpenEngineInBrowser(engineId: string, tabId: string) {
  actionError = null;
  try {
    if (settings && !settings.browserOnlyEngines.includes(engineId)) {
      const next = cloneSettings($state.snapshot(settings));
      next.browserOnlyEngines.push(engineId);
      settings = await api.setSettings(next);
    }
    await api.drawerOpenExternal(tabId);
    await api.drawerDismissBlock(tabId);
  } catch (e) {
    actionError = String(e);
  }
}

async function copyOcr() {
  actionError = null;
  try {
    await api.ocrCopy(editableText);
    copied = true;
    if (copyTimer) clearTimeout(copyTimer);
    copyTimer = setTimeout(() => {
      copied = false;
      copyTimer = null;
    }, 1600);
  } catch (e) {
    actionError = String(e);
  }
}

async function openLanguageSettings() {
  actionError = null;
  try {
    await api.openLanguageSettings();
  } catch (e) {
    actionError = String(e);
  }
}

async function translateOcr() {
  actionError = null;
  try {
    await api.ocrTranslate(editableText);
  } catch (e) {
    actionError = String(e);
  }
}

function onTabsWheel(e: WheelEvent) {
  if (!tabsEl || e.deltaY === 0) return;
  tabsEl.scrollLeft += e.deltaY;
}

function syncTheme(s: Settings | null, st: AccentStatus | null) {
  applyTheme(s?.theme ?? "dark", {
    accentHex: st?.accentHex ?? null,
    accentLightHex: st?.accentLightHex ?? null,
    supportsMica: st?.supportsMica ?? false,
  });
}

async function applyZoom(next: number) {
  const clamped = Math.min(1.5, Math.max(0.5, Math.round(next * 20) / 20));
  zoom = await api.drawerSetZoom(clamped);
}

function onKeyDown(e: KeyboardEvent) {
  const code = resolveKeyCode(e);
  if (code === "Escape") {
    e.preventDefault();
    if (pickerOpen) {
      pickerOpen = false;
    } else {
      void hideDrawer();
    }
    return;
  }
  if (e.ctrlKey && code === "KeyW" && activeTab) {
    e.preventDefault();
    void closeTab(activeTab.id);
    return;
  }
  if ((e.ctrlKey && code === "KeyR") || code === "F5") {
    if (activeIsEngineView) {
      e.preventDefault();
      void nav("reload");
    }
    return;
  }
  if (e.ctrlKey && activeIsEngineView) {
    if (e.key === "-" || e.code === "Minus" || e.code === "NumpadSubtract") {
      e.preventDefault();
      void applyZoom(zoom - 0.1);
      return;
    }
    if (e.key === "=" || e.key === "+" || e.code === "Equal" || e.code === "NumpadAdd") {
      e.preventDefault();
      void applyZoom(zoom + 0.1);
      return;
    }
    if (e.key === "0" || e.code === "Digit0" || e.code === "Numpad0") {
      e.preventDefault();
      void applyZoom(1);
      return;
    }
  }
  if (e.altKey && code === "ArrowLeft" && activeIsEngineView) {
    e.preventDefault();
    void nav("back");
    return;
  }
  if (e.altKey && code === "ArrowRight" && activeIsEngineView) {
    e.preventDefault();
    void nav("forward");
  }
}

onMount(() => {
  applyTheme("dark");
  let disposed = false;
  const unlisteners: (() => void)[] = [];
  // The accent colour can change in Windows while the drawer is open.
  const onFocus = () => {
    void api
      .accent()
      .then((st) => {
        if (disposed) return;
        status = st;
        syncTheme(settings, st);
      })
      .catch(() => undefined);
  };
  window.addEventListener("keydown", onKeyDown);
  window.addEventListener("focus", onFocus);

  void (async () => {
    const uState = await listen<DrawerState>("drawer:state", (ev) => {
      if (!disposed) drawer = ev.payload;
    });
    const uSettings = await listen<Settings>("settings:changed", (ev) => {
      if (!disposed) {
        settings = ev.payload;
        syncTheme(ev.payload, status);
      }
    });
    if (disposed) {
      uState();
      uSettings();
      return;
    }
    unlisteners.push(uState, uSettings);

    try {
      const [initialState, s, st, eng, initialZoom] = await Promise.all([
        api.drawerGetState(),
        api.settings(),
        api.accent().catch(() => null),
        api.engines(),
        api.drawerGetZoom().catch(() => 1),
      ]);
      if (!disposed) {
        drawer = initialState;
        settings = s;
        status = st;
        engines = eng;
        zoom = initialZoom;
        syncTheme(s, st);
      }
    } catch (e) {
      if (!disposed) actionError = String(e);
    }
  })();

  return () => {
    disposed = true;
    window.removeEventListener("keydown", onKeyDown);
    window.removeEventListener("focus", onFocus);
    if (copyTimer) clearTimeout(copyTimer);
    if (imageCopyTimer) clearTimeout(imageCopyTimer);
    for (const u of unlisteners) u();
  };
});
</script>

<div class="shell">
  <div class="chrome" bind:clientHeight={chromeH}>
    <!-- WinUI 3 TabView Strip -->
    <div class="tabstrip" data-tauri-drag-region>
      <div
        class="tabs"
        role="tablist"
        aria-label={tr("Results", "Результаты")}
        bind:this={tabsEl}
        onwheel={onTabsWheel}
      >
        {#each drawer.tabs as tab (tab.id)}
          <div
            class={["tab", { active: tab.id === drawer.active }]}
            role="tab"
            tabindex={tab.id === drawer.active ? 0 : -1}
            aria-selected={tab.id === drawer.active}
            onclick={() => void selectTab(tab.id)}
            onauxclick={(e) => {
              if (e.button === 1) void closeTab(tab.id, e);
            }}
            onkeydown={(e) => void onTabKeyDown(e, tab.id)}
          >
            {#if tab.status.state === "loading"}
              <span class="dot loading" title={tr("Loading", "Загрузка")}></span>
            {:else if tab.status.state === "blocked"}
              <span class="dot warn" title={tr("Verification", "Проверка")}></span>
            {:else if tab.status.state === "upload_failed"}
              <span class="dot warn" title={tr("The image was not uploaded", "Картинка не загружена")}></span>
            {:else if tab.status.state === "error"}
              <span class="dot err" title={tr("Error", "Ошибка")}></span>
            {/if}
            <span class="tab-title">{tab.title}</span>
            <button
              type="button"
              class="tab-close"
              tabindex="-1"
              title={tr("Close tab (Ctrl+W)", "Закрыть вкладку (Ctrl+W)")}
              aria-label={tr(`Close tab ${tab.title}`, `Закрыть вкладку ${tab.title}`)}
              onclick={(e) => void closeTab(tab.id, e)}
            >
              <svg viewBox="0 0 16 16" width="12" height="12" fill="none" stroke="currentColor" stroke-width="1.4" aria-hidden="true"><path d="M3 3l10 10M13 3L3 13" stroke-linecap="round" /></svg>
            </button>
          </div>
        {/each}
      </div>

      <div class="strip-actions">
        {#if activeTab || repeatId !== null}
          <button
            type="button"
            class={["fluent-icon-btn", { "active-toggle": pickerOpen }]}
            disabled={repeatId === null}
            title={repeatId === null
              ? tr("This image is no longer available. Select the area again.", "Этот фрагмент больше недоступен. Выделите область заново.")
              : tr("Send the same image to another engine", "Искать тот же фрагмент в другом поисковике")}
            aria-label={tr("Search the current image elsewhere", "Искать тот же фрагмент в другом поисковике")}
            onclick={() => (pickerOpen = !pickerOpen)}
          >
            <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true">
              <path d="M8 3.2v9.6M3.2 8h9.6" stroke-linecap="round" />
            </svg>
          </button>
        {/if}
        <button
          type="button"
          class="fluent-icon-btn"
          title={tr("Hide the panel (Esc)", "Скрыть панель (Esc)")}
          aria-label={tr("Hide the panel", "Скрыть панель")}
          onclick={() => void hideDrawer()}
        >
          <svg viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true">
            <path d="m4 4 8 8M12 4l-8 8" stroke-linecap="round" />
          </svg>
        </button>
      </div>
    </div>

    <!-- Navigation Toolbar (when an engine tab is active) -->
    {#if activeIsEngineView && activeTab}
      <div class="toolbar">
        <div class="nav-group">
          <button
            type="button"
            class="fluent-icon-btn"
            title={tr("Back (Alt+←)", "Назад (Alt+←)")}
            aria-label={tr("Back", "Назад")}
            onclick={() => void nav("back")}
          >
            <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true">
              <path d="M10 3.5 5.5 8l4.5 4.5" stroke-linecap="round" stroke-linejoin="round" />
            </svg>
          </button>
          <button
            type="button"
            class="fluent-icon-btn"
            title={tr("Forward (Alt+→)", "Вперёд (Alt+→)")}
            aria-label={tr("Forward", "Вперёд")}
            onclick={() => void nav("forward")}
          >
            <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true">
              <path d="M6 3.5 10.5 8 6 12.5" stroke-linecap="round" stroke-linejoin="round" />
            </svg>
          </button>
          <button
            type="button"
            class="fluent-icon-btn"
            title={tr("Reload (Ctrl+R)", "Обновить (Ctrl+R)")}
            aria-label={tr("Reload", "Обновить")}
            onclick={() => void nav("reload")}
          >
            <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
              <path d="M13 8a5 5 0 1 1-1.3-3.3M13 2.8v2.7h-2.7" stroke-linecap="round" stroke-linejoin="round" />
            </svg>
          </button>
        </div>

        <span class="host-pill type-caption" title={activeTab.url ?? ""}>
          {activeHost || activeTab.title}
        </span>

        <div class="zoom-group" role="group" aria-label={tr("Page zoom", "Масштаб страницы")}>
          <button
            type="button"
            class="fluent-icon-btn zoom-btn"
            title={tr("Zoom out (Ctrl+-)", "Уменьшить масштаб (Ctrl+-)")}
            aria-label={tr("Zoom out", "Уменьшить масштаб")}
            disabled={zoom <= 0.5}
            onclick={() => void applyZoom(zoom - 0.1)}
          >
            −
          </button>
          <button
            type="button"
            class="fluent-btn-subtle zoom-reset"
            title={tr("Reset zoom: 100% fits the page to the panel (Ctrl+0)", "Сбросить масштаб: 100% — страница по ширине панели (Ctrl+0)")}
            onclick={() => void applyZoom(1)}
          >
            {Math.round(zoom * 100)}%
          </button>
          <button
            type="button"
            class="fluent-icon-btn zoom-btn"
            title={tr("Zoom in (Ctrl++)", "Увеличить масштаб (Ctrl++)")}
            aria-label={tr("Zoom in", "Увеличить масштаб")}
            disabled={zoom >= 1.5}
            onclick={() => void applyZoom(zoom + 0.1)}
          >
            +
          </button>
        </div>

        <button
          type="button"
          class="fluent-btn-subtle ext-btn"
          title={tr("Open this page in the system browser", "Открыть текущую страницу в системном браузере")}
          onclick={() => void openExternal(activeTab.id)}
        >
          <span>{tr("In browser", "В браузер")}</span>
          <svg viewBox="0 0 16 16" width="12" height="12" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true">
            <path d="M6.5 3.5h6v6M12.5 3.5l-6.8 6.8M6.5 4.5H4a1 1 0 0 0-1 1v6.5a1 1 0 0 0 1 1h6.5a1 1 0 0 0 1-1V9.5" stroke-linecap="round" stroke-linejoin="round" />
          </svg>
        </button>
      </div>
    {/if}

    <!-- Inline "+ Another Engine" Picker for the Same RAM Screenshot -->
    {#if pickerOpen && repeatId !== null}
      <div class="engine-picker">
        <span class="type-caption picker-label">{tr("Same image →", "Тот же фрагмент →")}</span>
        <div class="picker-chips">
          {#each pickerEngines as spec (spec.id)}
            {const opensExternal = $derived(settings?.browserOnlyEngines.includes(spec.id) &&
              !spec.strategies.every((s) => s.type === "inject_file_input"))}
            <button
              type="button"
              class="fluent-btn chip-btn"
              onclick={() => void runOnLastCapture({ kind: "search", engineId: spec.id })}
            >
              <span>{spec.name}</span>
              {#if opensExternal}
                <span class="ext-mark" title={tr("Opens in the browser", "Откроется в браузере")}>↗</span>
              {/if}
            </button>
          {/each}
          <button
            type="button"
            class="fluent-btn chip-btn"
            onclick={() => void runOnLastCapture({ kind: "ocr" })}
          >
            OCR
          </button>
          <button
            type="button"
            class="fluent-btn chip-btn"
            onclick={() => void runOnLastCapture({ kind: "translate" })}
          >
            {tr("Translate", "Перевести")}
          </button>
          <button
            type="button"
            class="fluent-btn chip-btn"
            onclick={() => void copyImage()}
          >
            {imageCopied ? tr("Copied", "Скопировано") : tr("Copy", "Копировать")}
          </button>
        </div>
      </div>
    {/if}

    <!-- Captcha / Consent InfoBar -->
    {#if activeTab?.status.state === "blocked"}
      <div class="chrome-banner">
        <div class="fluent-infobar" data-severity="warning">
          <div class="banner-text">
            {#if activeTab.status.kind === "consent"}
              <strong>{tr("Consent page", "Страница согласия")}</strong> {tr("— confirm it below or open it in your browser.", "— подтвердите ниже или откройте в своём браузере.")}
            {:else}
              <strong>{tr("Verification required", "Требуется проверка")}</strong> {tr("— you can open the page in your main browser.", "— можно открыть страницу в основном браузере.")}
            {/if}
          </div>
          <div class="banner-actions">
            <button
              type="button"
              class="fluent-btn-accent"
              onclick={() => void openExternal(activeTab.id)}
            >
              {tr("Open in browser", "Открыть в браузере")}
            </button>
            {#if activeTab.content.type === "engine"}
              {const engId = $derived(activeTab.content.engineId)}
              <button
                type="button"
                class="fluent-btn"
                onclick={() => void alwaysOpenEngineInBrowser(engId, activeTab.id)}
              >
                {tr("Always in browser", "Всегда в браузере")}
              </button>
            {/if}
            <button
              type="button"
              class="fluent-icon-btn"
              aria-label={tr("Hide the notice", "Скрыть уведомление")}
              onclick={() => void api.drawerDismissBlock(activeTab.id)}
            >
              <svg viewBox="0 0 16 16" width="12" height="12" fill="none" stroke="currentColor" stroke-width="1.4" aria-hidden="true"><path d="M3 3l10 10M13 3L3 13" stroke-linecap="round" /></svg>
            </button>
          </div>
        </div>
      </div>
    {/if}

    <!-- The engine's page did not take the image -->
    {#if activeTab?.status.state === "upload_failed"}
      <div class="chrome-banner">
        <div class="fluent-infobar" data-severity="warning" role="status">
          <div class="banner-text">
            <strong>{activeTab.status.message}</strong>
            {#if repeatId !== null}
              {tr("Copy the image and paste it on the page, or try again.", "Скопируйте фрагмент и вставьте его на странице или повторите попытку.")}
            {:else}
              {tr("Select the area again.", "Выделите область заново.")}
            {/if}
          </div>
          <div class="banner-actions">
            {#if repeatId !== null && activeTab.content.type === "engine"}
              {const engId = $derived(activeTab.content.engineId)}
              <button
                type="button"
                class="fluent-btn-accent"
                onclick={() => void copyImage()}
              >
                {imageCopied ? tr("Copied", "Скопировано") : tr("Copy the image", "Копировать фрагмент")}
              </button>
              <button
                type="button"
                class="fluent-btn"
                onclick={() => void runOnLastCapture({ kind: "search", engineId: engId })}
              >
                {tr("Retry", "Повторить")}
              </button>
            {/if}
            <button
              type="button"
              class="fluent-icon-btn"
              aria-label={tr("Hide the notice", "Скрыть уведомление")}
              onclick={() => void api.drawerDismissBlock(activeTab.id)}
            >
              <svg viewBox="0 0 16 16" width="12" height="12" fill="none" stroke="currentColor" stroke-width="1.4" aria-hidden="true"><path d="M3 3l10 10M13 3L3 13" stroke-linecap="round" /></svg>
            </button>
          </div>
        </div>
      </div>
    {/if}

    {#if actionError}
      <div class="chrome-banner">
        <div class="fluent-infobar" data-severity="error">
          <span>{actionError}</span>
          <button
            type="button"
            class="fluent-icon-btn"
            aria-label={tr("Close", "Закрыть")}
            onclick={() => (actionError = null)}
          >
            <svg viewBox="0 0 16 16" width="12" height="12" fill="none" stroke="currentColor" stroke-width="1.4" aria-hidden="true"><path d="M3 3l10 10M13 3L3 13" stroke-linecap="round" /></svg>
          </button>
        </div>
      </div>
    {/if}

    {#if activeTab?.status.state === "loading"}
      <div class="fluent-progress"><div class="fluent-progress-bar"></div></div>
    {/if}
  </div>

  <!-- Body: rendered when active tab is OCR text, error, or empty -->
  {#if !activeTab}
    <div class="empty-state">
      <div class="empty-card">
        <p class="type-body-strong">{tr("No open tabs", "Нет открытых вкладок")}</p>
        <p class="type-caption">
          {tr("Select an area of the screen, or send the last image to another engine.", "Выделите область на экране или отправьте последний фрагмент в другой поисковик.")}
        </p>
        <div class="empty-actions">
          <button
            type="button"
            class="fluent-btn-accent"
            onclick={() => void api.triggerCapture()}
          >
            {tr("Select an area", "Выделить область")}
          </button>
          <button
            type="button"
            class="fluent-btn"
            onclick={() => void api.drawerOpenSettings()}
          >
            {tr("Settings", "Настройки")}
          </button>
        </div>
      </div>
    </div>
  {:else if activeTab.status.state === "error"}
    <div class="panel-body">
      <div class="fluent-infobar" data-severity="error">
        <div class="error-content">
          <strong class="type-body-strong">{tr("The action failed", "Не удалось выполнить действие")}</strong>
          <p class="error-msg">{activeTab.status.message}</p>
          <div class="error-actions">
            <button
              type="button"
              class="fluent-btn"
              onclick={() => void api.drawerOpenSettings()}
            >
              {tr("Open settings", "Открыть настройки")}
            </button>
            <button
              type="button"
              class="fluent-btn-subtle"
              onclick={() => void api.triggerCapture()}
            >
              {tr("New capture", "Выделить заново")}
            </button>
          </div>
        </div>
      </div>
    </div>
  {:else if activeTab.content.type === "text"}
    <div class="panel-body ocr-pane">
      <div class="ocr-header">
        <div class="ocr-meta">
          <span class="type-caption">{activeTab.content.engine}</span>
          {#each activeTab.content.languages as lang (lang)}
            <span class="meta-pill">{lang}</span>
          {/each}
          {#if activeTab.content.autoCopied}
            <span class="meta-pill success">{tr("Copied", "Скопировано")}</span>
          {/if}
        </div>
        <span class="type-caption">{tr("Words", "Слов")} {textStats.words} · {tr("Characters", "Символов")} {textStats.chars}</span>
      </div>

      {#if activeTab.content.missingLanguages.length > 0}
        <div class="fluent-infobar" data-severity="warning" role="status">
          <span>
            {tr("Missing OCR data for", "Нет данных OCR для следующих языков —")} {activeTab.content.missingLanguages.join(", ")}{tr(". Check the recognised text for errors.", ". Проверьте текст на ошибки.")}
          </span>
          {#if status?.platform === "windows"}
            <button
              type="button"
              class="fluent-btn infobar-btn"
              onclick={() => void openLanguageSettings()}
            >
              {tr("Language settings", "Параметры языка")}
            </button>
          {:else}
            <button
              type="button"
              class="fluent-btn infobar-btn"
              title={tr("The settings show the install commands", "Команды установки показаны в настройках")}
              onclick={() => void api.drawerOpenSettings()}
            >
              {tr("How to install", "Как установить")}
            </button>
          {/if}
        </div>
      {/if}

      <textarea
        aria-label={tr("Recognised text", "Распознанный текст")}
        class="fluent-textarea ocr-textarea"
        bind:value={editableText}
        spellcheck="false"
      ></textarea>

      <div class="ocr-footer">
        <button
          type="button"
          class="fluent-btn-accent"
          disabled={editableText.trim().length === 0}
          onclick={() => void copyOcr()}
        >
          {copied ? tr("Copied", "Скопировано") : tr("Copy", "Копировать")}
        </button>
        <button
          type="button"
          class="fluent-btn"
          disabled={editableText.trim().length === 0}
          onclick={() => void translateOcr()}
        >
          {tr("Translate", "Перевести")}
        </button>
        {#if repeatId !== null}
          <button
            type="button"
            class="fluent-btn-subtle"
            onclick={() => (pickerOpen = !pickerOpen)}
          >
            {tr("Search this image in…", "Искать фрагмент в…")}
          </button>
        {/if}
      </div>
    </div>
  {/if}
</div>

<style>
  .shell {
    height: 100vh;
    width: 100vw;
    display: flex;
    flex-direction: column;
    overflow: hidden;
    background: var(--bg-drawer-tint);
    border-left: 1px solid var(--acrylic-border);
  }

  :root[data-material="solid"] .shell {
    background: var(--bg-solid);
  }

  .chrome {
    display: flex;
    flex-direction: column;
    flex-shrink: 0;
    background: var(--layer-fill);
    border-bottom: 1px solid var(--divider);
  }

  .tabstrip {
    display: flex;
    align-items: flex-end;
    justify-content: space-between;
    gap: 6px;
    padding: 6px 8px 0;
    min-height: 40px;
  }

  .tabs {
    display: flex;
    align-items: flex-end;
    gap: 3px;
    flex: 1;
    min-width: 0;
    overflow-x: auto;
    scrollbar-width: none;
  }

  .tabs::-webkit-scrollbar {
    display: none;
  }

  .tab {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    max-width: 200px;
    min-width: 72px;
    height: 32px;
    padding: 0 4px 0 10px;
    border-radius: var(--radius-md) var(--radius-md) 0 0;
    border: 1px solid transparent;
    border-bottom: none;
    background: transparent;
    color: var(--fg-secondary);
    font-size: 12px;
    flex-shrink: 0;
    transition:
      background-color 120ms var(--ease-fluent),
      color 120ms var(--ease-fluent);
  }

  /* The strip clips overflow, so the focus ring is drawn inside. */
  .tab:focus-visible {
    outline-offset: -2px;
    box-shadow: none;
  }

  .tab:hover {
    background: var(--subtle-hover);
    color: var(--fg-primary);
  }

  .tab.active {
    background: var(--card-bg);
    border-color: var(--stroke-surface);
    color: var(--fg-primary);
    font-weight: 600;
  }

  .tab-title {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .tab-close {
    margin-left: auto;
    border: none;
    background: transparent;
    color: var(--fg-secondary);
    width: 32px;
    height: 24px;
    padding: 0;
    border-radius: var(--radius-sm);
    font-size: 12px;
    display: grid;
    place-items: center;
  }

  .tab-close:hover {
    opacity: 1;
    background: var(--subtle-hover);
  }

  .dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    flex-shrink: 0;
  }

  .dot.loading {
    background: var(--accent);
    animation: pulse 1.1s ease-in-out infinite;
  }

  .dot.warn {
    background: var(--warn-fg);
  }

  .dot.err {
    background: var(--error-fg);
  }

  @keyframes pulse {
    0%,
    100% {
      opacity: 0.35;
    }
    50% {
      opacity: 1;
    }
  }

  .strip-actions {
    display: flex;
    align-items: center;
    gap: 2px;
    padding-bottom: 4px;
    flex-shrink: 0;
  }

  .active-toggle {
    background: var(--info-bg);
    color: var(--accent);
  }

  .toolbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 5px 10px;
    border-top: 1px solid var(--divider);
    background: var(--card-bg);
  }

  .nav-group {
    display: flex;
    align-items: center;
    gap: 2px;
    flex-shrink: 0;
  }

  .host-pill {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    padding: 3px 8px;
    border-radius: var(--radius-sm);
    background: var(--control-bg);
    border: 1px solid var(--stroke-control);
    text-align: center;
  }

  .ext-btn {
    flex-shrink: 0;
    font-size: 12px;
    padding: 4px 8px;
  }

  .zoom-group {
    display: inline-flex;
    align-items: center;
    gap: 1px;
    flex-shrink: 0;
    border-radius: var(--radius-sm);
    background: var(--control-bg);
    border: 1px solid var(--stroke-control);
  }

  .zoom-btn {
    width: 32px;
    height: 30px;
    min-height: 30px;
    font-size: 14px;
    line-height: 1;
  }

  .zoom-reset {
    min-width: 42px;
    height: 30px;
    min-height: 30px;
    padding: 0 5px;
    font-size: 12px;
    font-variant-numeric: tabular-nums;
    color: var(--fg-secondary);
  }

  .engine-picker {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px 10px;
    border-top: 1px solid var(--divider);
    background: var(--card-bg);
  }

  .picker-label {
    font-weight: 600;
  }

  .picker-chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .chip-btn {
    font-size: 12px;
    padding: 4px 9px;
  }

  .ext-mark {
    font-size: 12px;
  }

  .chrome-banner {
    padding: 6px 10px 8px;
    border-top: 1px solid var(--divider);
  }

  .banner-text {
    min-width: 0;
    font-size: 14px;
    line-height: 20px;
  }

  .banner-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
    flex-wrap: wrap;
  }

  .panel-body {
    flex: 1;
    min-height: 0;
    padding: 14px;
    display: flex;
    flex-direction: column;
    gap: 12px;
    overflow-y: auto;
  }

  .empty-state {
    flex: 1;
    display: grid;
    place-items: center;
    padding: 24px;
  }

  .empty-card {
    max-width: 340px;
    padding: 20px;
    border-radius: var(--radius-md);
    background: var(--card-bg);
    border: 1px solid var(--stroke-surface);
    display: flex;
    flex-direction: column;
    gap: 8px;
    text-align: center;
  }

  .empty-card p {
    margin: 0;
  }

  .empty-actions {
    display: flex;
    justify-content: center;
    gap: 8px;
    margin-top: 6px;
  }

  .error-content {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .error-msg {
    margin: 0;
    white-space: pre-wrap;
    line-height: 1.5;
  }

  .error-actions {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }

  .infobar-btn {
    flex-shrink: 0;
  }

  @media (forced-colors: active) {
    .tab.active {
      forced-color-adjust: none;
      background: Highlight;
      color: HighlightText;
    }

    .dot {
      forced-color-adjust: none;
      background: Highlight;
    }
  }

  .ocr-pane {
    overflow: hidden;
  }

  .ocr-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    flex-wrap: wrap;
  }

  .ocr-meta {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .meta-pill {
    font-size: 12px;
    line-height: 16px;
    padding: 1px 7px;
    border-radius: var(--radius-pill);
    background: var(--control-bg);
    border: 1px solid var(--stroke-control);
    color: var(--fg-secondary);
  }

  .meta-pill.success {
    background: var(--success-bg);
    border-color: var(--success-border);
    color: var(--success-fg);
  }

  .ocr-textarea {
    flex: 1;
    min-height: 0;
    width: 100%;
    resize: none;
    line-height: 1.55;
    padding: 12px;
  }

  .ocr-footer {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
</style>
