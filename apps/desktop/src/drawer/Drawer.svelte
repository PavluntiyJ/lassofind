<script lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { onMount } from "svelte";
import type { DrawerState, DrawerTab } from "$contracts";

let drawer = $state<DrawerState>({ tabs: [], active: null });
let editableText = $state("");
let copied = $state(false);
let actionError = $state<string | null>(null);

const activeTab = $derived<DrawerTab | null>(
  drawer.tabs.find((t) => t.id === drawer.active) ?? null,
);

$effect(() => {
  if (activeTab?.content.type === "text") {
    editableText = activeTab.content.text;
    actionError = null;
  }
});

function selectTab(id: string) {
  invoke("drawer_select_tab", { id });
}

function closeTab(id: string, e: MouseEvent) {
  e.stopPropagation();
  invoke("drawer_close_tab", { id });
}

function nav(action: "back" | "forward" | "reload") {
  invoke("drawer_nav", { action });
}

function openExternal() {
  invoke("drawer_open_external", { id: activeTab?.id ?? "" });
}

function hideDrawer() {
  invoke("drawer_hide");
}

async function copyText() {
  actionError = null;
  try {
    await invoke("ocr_copy", { text: editableText });
    copied = true;
    setTimeout(() => {
      copied = false;
    }, 1800);
  } catch (e) {
    actionError = String(e);
  }
}

async function translateText() {
  actionError = null;
  try {
    await invoke("ocr_translate", { text: editableText });
  } catch (e) {
    actionError = String(e);
  }
}

onMount(() => {
  let unlisten: (() => void) | undefined;
  (async () => {
    drawer = await invoke<DrawerState>("drawer_get_state");
    unlisten = await listen<DrawerState>("drawer:state", (ev) => {
      drawer = ev.payload;
    });
  })();
  return () => {
    unlisten?.();
  };
});
</script>

<div class="shell">
  <header class="tabbar">
    <div class="tabs" role="tablist">
      {#each drawer.tabs as tab (tab.id)}
        <div
          class="tab"
          class:active={tab.id === drawer.active}
          role="tab"
          tabindex="0"
          aria-selected={tab.id === drawer.active}
          onclick={() => selectTab(tab.id)}
          onkeydown={(e) => {
            if (e.key === "Enter" || e.key === " ") selectTab(tab.id);
          }}
        >
          <span
            class="dot"
            class:loading={tab.status.state === "loading"}
            class:ready={tab.status.state === "ready"}
            class:blocked={tab.status.state === "blocked"}
            class:err={tab.status.state === "error"}
          ></span>
          <span class="tab-title">{tab.title}</span>
          <button
            type="button"
            class="close-tab"
            aria-label={`Закрыть ${tab.title}`}
            onclick={(e) => closeTab(tab.id, e)}
          >
            ×
          </button>
        </div>
      {/each}
    </div>

    <div class="controls">
      {#if activeTab?.status.state === "blocked"}
        <button type="button" class="captcha-btn" onclick={openExternal}>
          Капча → в браузер
        </button>
      {/if}
      {#if activeTab?.content.type === "engine"}
        <button type="button" title="Назад" onclick={() => nav("back")}>←</button>
        <button type="button" title="Вперёд" onclick={() => nav("forward")}>→</button>
        <button type="button" title="Обновить" onclick={() => nav("reload")}>↻</button>
        <button type="button" title="Открыть в браузере" onclick={openExternal}>↗</button>
      {/if}
      <button type="button" title="Скрыть панель" onclick={hideDrawer}>✕</button>
    </div>
  </header>

  {#if !activeTab}
    <section class="body empty">
      <p class="muted">Нет активных вкладок</p>
    </section>
  {:else if activeTab.status.state === "error"}
    <section class="body">
      <div class="error-card">
        <h2>Не удалось выполнить действие</h2>
        <p>{activeTab.status.message}</p>
      </div>
    </section>
  {:else if activeTab.content.type === "text"}
    <section class="body ocr-body">
      <div class="ocr-header">
        <span class="muted">Движок: {activeTab.content.engine}</span>
        <div class="ocr-actions">
          <button type="button" class="primary" onclick={copyText}>
            {copied ? "Скопировано!" : "Скопировать"}
          </button>
          <button type="button" onclick={translateText}>Перевести</button>
        </div>
      </div>
      {#if actionError}<p class="error">{actionError}</p>{/if}
      <textarea bind:value={editableText} spellcheck="false"></textarea>
    </section>
  {/if}
</div>

<style>
  .shell {
    height: 100vh;
    display: flex;
    flex-direction: column;
    background: var(--bg);
    color: var(--fg);
  }
  .tabbar {
    height: 48px;
    flex: 0 0 48px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 0 10px;
    background: rgba(255, 255, 255, 0.04);
    border-bottom: 1px solid var(--glass-border);
    box-sizing: border-box;
  }
  .tabs {
    display: flex;
    align-items: center;
    gap: 6px;
    overflow-x: auto;
    min-width: 0;
  }
  .tab {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 5px 8px 5px 10px;
    border-radius: 10px;
    background: rgba(255, 255, 255, 0.04);
    border: 1px solid transparent;
    font-size: 12px;
    cursor: pointer;
    white-space: nowrap;
  }
  .tab.active {
    background: rgba(138, 180, 255, 0.16);
    border-color: rgba(138, 180, 255, 0.45);
  }
  .dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--muted);
  }
  .dot.loading {
    background: #8ab4ff;
    animation: pulse 0.9s ease-in-out infinite alternate;
  }
  .dot.ready {
    background: #69db7c;
  }
  .dot.blocked {
    background: #fcc419;
  }
  .dot.err {
    background: #ff6b6b;
  }
  @keyframes pulse {
    from {
      opacity: 0.35;
    }
    to {
      opacity: 1;
    }
  }
  .close-tab {
    border: 0;
    background: transparent;
    color: var(--muted);
    cursor: pointer;
    padding: 0 3px;
    font-size: 14px;
    line-height: 1;
  }
  .close-tab:hover {
    color: var(--fg);
  }
  .controls {
    display: flex;
    align-items: center;
    gap: 4px;
    flex-shrink: 0;
  }
  button {
    font: inherit;
    font-size: 12px;
    padding: 5px 9px;
    border-radius: 8px;
    border: 1px solid var(--glass-border);
    background: rgba(255, 255, 255, 0.06);
    color: var(--fg);
    cursor: pointer;
  }
  button:hover {
    background: rgba(255, 255, 255, 0.13);
  }
  button.primary {
    background: var(--accent);
    color: #0f1115;
    border-color: transparent;
    font-weight: 600;
  }
  button.captcha-btn {
    background: rgba(252, 196, 25, 0.2);
    border-color: rgba(252, 196, 25, 0.6);
    color: #ffe066;
    font-weight: 600;
  }
  .body {
    flex: 1;
    min-height: 0;
    padding: 16px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .empty {
    justify-content: center;
    align-items: center;
  }
  .ocr-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
  }
  .ocr-actions {
    display: flex;
    gap: 8px;
  }
  textarea {
    flex: 1;
    width: 100%;
    box-sizing: border-box;
    resize: none;
    border-radius: 12px;
    padding: 12px;
    border: 1px solid var(--glass-border);
    background: rgba(0, 0, 0, 0.35);
    color: var(--fg);
    font: inherit;
    font-size: 14px;
    line-height: 1.5;
  }
  .error-card {
    padding: 16px;
    border-radius: 12px;
    background: rgba(255, 107, 107, 0.1);
    border: 1px solid rgba(255, 107, 107, 0.35);
  }
  .error-card h2 {
    margin: 0 0 6px;
    font-size: 15px;
    color: #ff9c9c;
  }
  .error-card p,
  .muted {
    margin: 0;
    font-size: 13px;
    color: var(--muted);
  }
  .error {
    margin: 0;
    color: #ff9c9c;
    font-size: 13px;
  }
</style>
