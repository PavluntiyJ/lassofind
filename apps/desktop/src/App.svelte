<script lang="ts">
import type { EngineSpec, Settings } from "$contracts";
import { type AppStatus, api } from "./lib/api";

let status = $state<AppStatus | null>(null);
let engines = $state<EngineSpec[]>([]);
let settings = $state<Settings | null>(null);
let error = $state<string | null>(null);

async function load() {
  try {
    [status, engines, settings] = await Promise.all([api.status(), api.engines(), api.settings()]);
  } catch (e) {
    error = String(e);
  }
}

load();
</script>

<main>
  <header>
    <h1>Visual Search</h1>
    {#if status}<span class="muted">v{status.version} · {status.session}</span>{/if}
  </header>

  {#if error}
    <p class="error">{error}</p>
  {/if}

  {#if status && settings}
    <section class="card">
      <h2>Горячая клавиша</h2>
      <p><kbd>{settings.hotkey}</kbd> — {status.hotkey}</p>
      {#if status.hotkeyError}<p class="error">{status.hotkeyError}</p>{/if}
      <p class="muted">Захват: {status.capture.backend}{status.capture.silent ? "" : " (может спросить разрешение)"}</p>
      <p class="muted">OCR: {status.ocrEngines.length ? status.ocrEngines.join(", ") : "не найден"}</p>
    </section>

    <section class="card">
      <h2>Поисковики</h2>
      <ul>
        {#each engines as engine (engine.id)}
          <li>
            <span>{engine.name}</span>
            <span class="muted">{engine.strategies.map((s) => s.type).join(" → ")}</span>
          </li>
        {/each}
      </ul>
    </section>
  {/if}
</main>

<style>
  main {
    max-width: 640px;
    margin: 0 auto;
    padding: 24px;
    display: grid;
    gap: 16px;
  }
  header {
    display: flex;
    align-items: baseline;
    gap: 12px;
  }
  h1 {
    margin: 0;
    font-size: 22px;
  }
  h2 {
    margin: 0 0 8px;
    font-size: 15px;
  }
  .card {
    padding: 16px 20px;
    border-radius: 16px;
    background: var(--glass);
    border: 1px solid var(--glass-border);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 6px;
  }
  li {
    display: flex;
    justify-content: space-between;
  }
  .muted {
    color: var(--muted);
    font-size: 13px;
  }
  .error {
    color: #ff9c9c;
  }
  kbd {
    padding: 2px 8px;
    border-radius: 6px;
    background: rgba(255, 255, 255, 0.1);
  }
</style>
