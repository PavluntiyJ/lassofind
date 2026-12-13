<script lang="ts">
import type { EngineSpec, Settings, TranslateProvider } from "$contracts";
import { type AppStatus, api } from "./lib/api";

let status = $state<AppStatus | null>(null);
let engines = $state<EngineSpec[]>([]);
let settings = $state<Settings | null>(null);
let error = $state<string | null>(null);
let saveNotice = $state<string | null>(null);
let saving = $state(false);
let capturingHotkey = $state(false);
let ocrLangsInput = $state("ru, en");

const engineMap = $derived(new Map(engines.map((e) => [e.id, e])));

const orderedEngines = $derived.by(() => {
  if (!settings) return engines;
  const known = new Set(settings.engineOrder);
  const list: EngineSpec[] = [];
  for (const id of settings.engineOrder) {
    const spec = engineMap.get(id);
    if (spec) list.push(spec);
  }
  for (const spec of engines) {
    if (!known.has(spec.id)) list.push(spec);
  }
  return list;
});

async function load() {
  try {
    const [st, eng, cfg] = await Promise.all([api.status(), api.engines(), api.settings()]);
    status = st;
    engines = eng;
    settings = cfg;
    ocrLangsInput = cfg.ocrLanguages.join(", ");
  } catch (e) {
    error = String(e);
  }
}

async function persist(next: Settings) {
  saving = true;
  error = null;
  saveNotice = null;
  try {
    const saved = await api.setSettings(next);
    settings = saved;
    ocrLangsInput = saved.ocrLanguages.join(", ");
    status = await api.status();
    saveNotice = "Сохранено";
    setTimeout(() => {
      if (saveNotice === "Сохранено") saveNotice = null;
    }, 2000);
  } catch (e) {
    error = String(e);
  } finally {
    saving = false;
  }
}

function toggleList(list: string[], id: string, add: boolean): string[] {
  const set = new Set(list);
  if (add) set.add(id);
  else set.delete(id);
  return [...set];
}

function setEngineEnabled(id: string, enabled: boolean) {
  if (!settings) return;
  persist({
    ...settings,
    disabledEngines: toggleList(settings.disabledEngines, id, !enabled),
  });
}

function setEngineBrowserOnly(id: string, browserOnly: boolean) {
  if (!settings) return;
  persist({
    ...settings,
    browserOnlyEngines: toggleList(settings.browserOnlyEngines, id, browserOnly),
  });
}

function moveEngine(id: string, delta: -1 | 1) {
  if (!settings) return;
  const order = orderedEngines.map((e) => e.id);
  const idx = order.indexOf(id);
  const nextIdx = idx + delta;
  const cur = order[idx];
  const other = order[nextIdx];
  if (idx < 0 || nextIdx < 0 || cur === undefined || other === undefined) return;
  order[idx] = other;
  order[nextIdx] = cur;
  persist({ ...settings, engineOrder: order });
}

function formatKeyEvent(e: KeyboardEvent): string | null {
  if (["Control", "Alt", "Shift", "Meta"].includes(e.key)) return null;
  const mods: string[] = [];
  if (e.ctrlKey) mods.push("Ctrl");
  if (e.altKey) mods.push("Alt");
  if (e.shiftKey) mods.push("Shift");
  if (e.metaKey) mods.push("Super");

  let key = e.key;
  if (key === " ") key = "Space";
  else if (key.length === 1 && /^[a-z0-9]$/i.test(key)) key = key.toUpperCase();
  else if (/^F([1-9]|1[0-9]|2[0-4])$/i.test(key)) key = key.toUpperCase();
  else if (
    !["PrintScreen", "Insert", "Delete", "Home", "End", "PageUp", "PageDown", "Pause"].includes(key)
  ) {
    return null;
  }
  return [...mods, key].join("+");
}

function onHotkeyKeydown(e: KeyboardEvent) {
  if (!capturingHotkey || !settings) return;
  e.preventDefault();
  e.stopPropagation();
  if (e.key === "Escape") {
    capturingHotkey = false;
    return;
  }
  const combo = formatKeyEvent(e);
  if (combo) {
    capturingHotkey = false;
    settings = { ...settings, hotkey: combo };
    persist(settings);
  }
}

function commitOcrLanguages() {
  if (!settings) return;
  const parsed = ocrLangsInput
    .split(/[\s,;]+/)
    .map((s) => s.trim())
    .filter(Boolean);
  if (parsed.length === 0) return;
  persist({ ...settings, ocrLanguages: parsed });
}

load();
</script>

<main>
  <header>
    <div>
      <h1>Visual Search</h1>
      {#if status}<span class="muted">v{status.version} · {status.session}</span>{/if}
    </div>
    <div class="header-actions">
      {#if saveNotice}<span class="badge-ok">{saveNotice}</span>{/if}
      <button type="button" class="primary" onclick={() => api.triggerCapture()}>
        Выделить область{settings ? ` (${settings.hotkey})` : ""}
      </button>
    </div>
  </header>

  {#if error}
    <p class="error">{error}</p>
  {/if}

  {#if status && settings}
    <section class="card">
      <h2>Горячая клавиша и система</h2>
      <div class="row">
        <div class="hotkey-controls">
          <input
            id="hotkey-input"
            type="text"
            aria-label="Горячая клавиша"
            bind:value={settings.hotkey}
            readonly={capturingHotkey}
            onkeydown={onHotkeyKeydown}
            placeholder="Alt+S"
          />
          <button
            type="button"
            class="secondary"
            onclick={() => {
              capturingHotkey = !capturingHotkey;
            }}
          >
            {capturingHotkey ? "Нажмите клавиши…" : "Записать"}
          </button>
          <button type="button" class="secondary" disabled={saving} onclick={() => settings && persist(settings)}>
            Применить
          </button>
        </div>
        <span class="muted">{status.hotkey === "external_only" ? "Через системный шорткат" : "Системная"}</span>
      </div>
      {#if status.hotkeyError}<p class="error">{status.hotkeyError}</p>{/if}
      <p class="muted">
        Захват: {status.capture.backend}{status.capture.silent ? "" : " (может спросить разрешение)"}
      </p>
      <p class="muted">OCR: {status.ocrEngines.length ? status.ocrEngines.join(", ") : "не найден"}</p>
      <label class="checkbox-row" for="autostart-toggle">
        <input
          id="autostart-toggle"
          type="checkbox"
          checked={settings.launchAtLogin}
          onchange={(e) =>
            settings && persist({ ...settings, launchAtLogin: e.currentTarget.checked })}
        />
        <span>Запускать свернутым в трей при входе в систему</span>
      </label>
    </section>

    <section class="card">
      <h2>Где открывать результаты</h2>
      <div class="segmented">
        <button
          type="button"
          class:active={settings.resultMode === "browser"}
          onclick={() => settings && persist({ ...settings, resultMode: "browser" })}
        >
          Системный браузер
        </button>
        <button
          type="button"
          class:active={settings.resultMode === "drawer"}
          onclick={() => settings && persist({ ...settings, resultMode: "drawer" })}
        >
          Встроенная панель
        </button>
      </div>
      {#if settings.resultMode === "drawer"}
        <div class="row spaced">
          <span class="muted">Профиль встроенной панели</span>
          <select
            aria-label="Профиль встроенной панели"
            value={settings.webviewProfile}
            onchange={(e) =>
              settings &&
              persist({
                ...settings,
                webviewProfile: e.currentTarget.value as Settings["webviewProfile"],
              })}
          >
            <option value="persistent">Постоянный (меньше капч)</option>
            <option value="ephemeral">Очищать при закрытии</option>
          </select>
        </div>
      {/if}
    </section>

    <section class="card">
      <h2>Поисковики</h2>
      <ul class="engines">
        {#each orderedEngines as engine, i (engine.id)}
          {@const enabled = !settings.disabledEngines.includes(engine.id)}
          {@const browserOnly = settings.browserOnlyEngines.includes(engine.id)}
          <li>
            <div class="engine-main">
              <input
                id={`eng-${engine.id}`}
                type="checkbox"
                checked={enabled}
                onchange={(e) => setEngineEnabled(engine.id, e.currentTarget.checked)}
              />
              <label for={`eng-${engine.id}`}>{engine.name}</label>
              <span class="muted strategy">{engine.strategies.map((s) => s.type).join(" → ")}</span>
            </div>
            <div class="engine-controls">
              <label class="mini-check" title="Открывать в системном браузере даже в режиме панели">
                <input
                  type="checkbox"
                  checked={browserOnly}
                  onchange={(e) => setEngineBrowserOnly(engine.id, e.currentTarget.checked)}
                />
                <span>В браузер</span>
              </label>
              <button
                type="button"
                class="icon-btn"
                disabled={i === 0}
                onclick={() => moveEngine(engine.id, -1)}
                title="Выше"
              >
                ↑
              </button>
              <button
                type="button"
                class="icon-btn"
                disabled={i === orderedEngines.length - 1}
                onclick={() => moveEngine(engine.id, 1)}
                title="Ниже"
              >
                ↓
              </button>
            </div>
          </li>
        {/each}
      </ul>
    </section>

    <section class="card">
      <h2>Распознавание текста (OCR) и перевод</h2>
      <div class="grid-form">
        <label for="ocr-langs">Языки OCR</label>
        <div class="inline-field">
          <input
            id="ocr-langs"
            type="text"
            bind:value={ocrLangsInput}
            placeholder="ru, en"
          />
          <button type="button" class="secondary" onclick={commitOcrLanguages}>ОК</button>
        </div>

        <label for="translate-provider">Переводчик</label>
        <select
          id="translate-provider"
          value={settings.translateProvider}
          onchange={(e) =>
            settings &&
            persist({
              ...settings,
              translateProvider: e.currentTarget.value as TranslateProvider,
            })}
        >
          <option value="google">Google Translate</option>
          <option value="yandex">Яндекс Переводчик</option>
          <option value="deepl">DeepL</option>
        </select>

        <label for="translate-target">Язык перевода</label>
        <input
          id="translate-target"
          type="text"
          value={settings.translateTarget}
          onchange={(e) =>
            settings && persist({ ...settings, translateTarget: e.currentTarget.value.trim() || "ru" })}
        />
      </div>
      <label class="checkbox-row spaced" for="copy-ocr">
        <input
          id="copy-ocr"
          type="checkbox"
          checked={settings.copyOcrText}
          onchange={(e) =>
            settings && persist({ ...settings, copyOcrText: e.currentTarget.checked })}
        />
        <span>Сразу копировать распознанный текст в буфер обмена</span>
      </label>
    </section>
  {/if}
</main>

<style>
  main {
    max-width: 680px;
    margin: 0 auto;
    padding: 20px 24px 32px;
    display: grid;
    gap: 14px;
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }
  .header-actions {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  h1 {
    margin: 0;
    font-size: 20px;
  }
  h2 {
    margin: 0 0 10px;
    font-size: 14px;
    font-weight: 600;
  }
  .card {
    padding: 14px 18px;
    border-radius: 16px;
    background: var(--glass);
    border: 1px solid var(--glass-border);
    display: grid;
    gap: 8px;
  }
  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
  }
  .spaced {
    margin-top: 4px;
  }
  .hotkey-controls {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  input[type="text"],
  select {
    background: rgba(0, 0, 0, 0.35);
    color: var(--fg);
    border: 1px solid var(--glass-border);
    border-radius: 10px;
    padding: 6px 10px;
    font: inherit;
    font-size: 13px;
  }
  button {
    font: inherit;
    font-size: 13px;
    border-radius: 10px;
    border: 1px solid transparent;
    padding: 7px 12px;
    cursor: pointer;
    color: var(--fg);
    background: rgba(255, 255, 255, 0.08);
  }
  button:hover:not(:disabled) {
    background: rgba(255, 255, 255, 0.14);
  }
  button:disabled {
    opacity: 0.4;
    cursor: default;
  }
  button.primary {
    background: var(--accent);
    color: #0b0e14;
    font-weight: 600;
  }
  button.primary:hover {
    background: #a4c6ff;
  }
  .segmented {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px;
  }
  .segmented button.active {
    background: rgba(138, 180, 255, 0.18);
    border-color: var(--accent);
    color: var(--accent);
  }
  .engines {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 8px;
  }
  .engines li {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 10px;
    padding: 6px 8px;
    border-radius: 10px;
    background: rgba(0, 0, 0, 0.2);
  }
  .engine-main,
  .engine-controls {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .strategy {
    font-size: 11px;
  }
  .mini-check,
  .checkbox-row {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 13px;
    cursor: pointer;
  }
  .mini-check {
    font-size: 12px;
    color: var(--muted);
  }
  .icon-btn {
    padding: 4px 8px;
    font-size: 12px;
  }
  .grid-form {
    display: grid;
    grid-template-columns: 140px 1fr;
    gap: 8px 12px;
    align-items: center;
    font-size: 13px;
  }
  .inline-field {
    display: flex;
    gap: 8px;
  }
  .inline-field input {
    flex: 1;
  }
  .muted {
    margin: 0;
    color: var(--muted);
    font-size: 12px;
  }
  .error {
    margin: 0;
    color: #ff9c9c;
    font-size: 13px;
  }
  .badge-ok {
    font-size: 12px;
    color: #8ce99a;
  }
</style>
