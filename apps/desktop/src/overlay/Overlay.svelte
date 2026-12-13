<script lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { onMount } from "svelte";
import type { ActionButton, OverlayArm, OverlaySubmit } from "$contracts";
import {
  appendLassoPoint,
  boundingCssRect,
  buildSelection,
  type CssPoint,
  type CssRect,
  computeBarPosition,
  isUsableSelection,
  normalizeCssRect,
  toPhysicalRect,
} from "./selection";

const win = getCurrentWebviewWindow();
const windowLabel = win.label;

let arm = $state<OverlayArm | null>(null);
let mode = $state<"rect" | "lasso">("rect");
let dragging = $state(false);
let dragStart = $state<CssPoint | null>(null);
let dragEnd = $state<CssPoint | null>(null);
let lassoPoints = $state<CssPoint[]>([]);
let viewportW = $state(window.innerWidth);
let viewportH = $state(window.innerHeight);
let barEl = $state<HTMLDivElement | null>(null);

const activeRect = $derived.by<CssRect | null>(() => {
  if (mode === "lasso") {
    if (lassoPoints.length < 2) return null;
    return boundingCssRect(lassoPoints);
  }
  if (!dragStart || !dragEnd) return null;
  return normalizeCssRect(dragStart, dragEnd);
});

const hasSelection = $derived(!dragging && activeRect !== null && isUsableSelection(activeRect));

const physDims = $derived.by(() => {
  if (!arm || !activeRect) return null;
  return toPhysicalRect(
    activeRect,
    { width: viewportW, height: viewportH },
    { width: arm.monitor.bounds.width, height: arm.monitor.bounds.height },
  );
});

const barPos = $derived.by(() => {
  if (!activeRect || !hasSelection) return { left: 16, top: 16 };
  const w = barEl?.offsetWidth ?? 380;
  const h = barEl?.offsetHeight ?? 44;
  return computeBarPosition(activeRect, w, h, { width: viewportW, height: viewportH });
});

const lassoPath = $derived.by(() => {
  if (lassoPoints.length < 2) return "";
  const pts = lassoPoints.map((p) => `${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(" L ");
  return dragging ? `M ${pts}` : `M ${pts} Z`;
});

function resetSelection() {
  dragging = false;
  dragStart = null;
  dragEnd = null;
  lassoPoints = [];
}

async function cancel() {
  const epoch = arm?.epoch ?? 0;
  arm = null;
  resetSelection();
  await invoke("overlay_cancel", { epoch });
}

async function submitAction(btn: ActionButton) {
  if (!arm || !activeRect || !isUsableSelection(activeRect)) return;
  const selection = buildSelection(
    mode,
    activeRect,
    lassoPoints,
    { width: viewportW, height: viewportH },
    { width: arm.monitor.bounds.width, height: arm.monitor.bounds.height },
  );
  const submit: OverlaySubmit = {
    epoch: arm.epoch,
    monitorId: arm.monitor.id,
    selection,
    action: btn.action,
  };
  arm = null;
  resetSelection();
  await invoke("overlay_submit", { submit });
}

async function onFrameReady(img: HTMLImageElement, armedEpoch: number) {
  try {
    await img.decode();
  } catch {
    // Decode errors still proceed so the window is not stuck hidden.
  }
  await new Promise<void>((resolve) =>
    requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
  );
  if (arm?.epoch === armedEpoch) {
    await invoke("overlay_ready", { epoch: armedEpoch, label: windowLabel });
  }
}

function onPointerDown(e: PointerEvent) {
  if (!arm) return;
  if (e.button === 2) {
    e.preventDefault();
    cancel();
    return;
  }
  if (e.button !== 0) return;
  if (e.target instanceof HTMLElement && e.target.closest("[data-ui]")) return;

  if (e.shiftKey) mode = "lasso";
  const pt = { x: e.clientX, y: e.clientY };
  dragging = true;
  if (mode === "lasso") {
    dragStart = null;
    dragEnd = null;
    lassoPoints = [pt];
  } else {
    lassoPoints = [];
    dragStart = pt;
    dragEnd = pt;
  }
  (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
}

function onPointerMove(e: PointerEvent) {
  if (!dragging) return;
  const pt = { x: e.clientX, y: e.clientY };
  if (mode === "lasso") {
    lassoPoints = appendLassoPoint(lassoPoints, pt);
  } else {
    dragEnd = pt;
  }
}

function onPointerUp(e: PointerEvent) {
  if (!dragging) return;
  dragging = false;
  if ((e.currentTarget as HTMLElement).hasPointerCapture(e.pointerId)) {
    (e.currentTarget as HTMLElement).releasePointerCapture(e.pointerId);
  }
  if (activeRect && !isUsableSelection(activeRect)) {
    resetSelection();
  }
}

function onKeyDown(e: KeyboardEvent) {
  if (!arm) return;
  if (e.key === "Escape") {
    e.preventDefault();
    cancel();
    return;
  }
  if (e.key.toLowerCase() === "l") {
    mode = mode === "rect" ? "lasso" : "rect";
    resetSelection();
    return;
  }
  if (!hasSelection) return;
  const key = e.key.toUpperCase();
  const hit = arm.actions.find((a) => a.shortcut?.toUpperCase() === key);
  if (hit) {
    e.preventDefault();
    submitAction(hit);
  }
}

onMount(() => {
  const onResize = () => {
    viewportW = window.innerWidth;
    viewportH = window.innerHeight;
  };
  window.addEventListener("resize", onResize);
  window.addEventListener("keydown", onKeyDown);

  let unlistenArm: (() => void) | undefined;
  let unlistenDisarm: (() => void) | undefined;

  (async () => {
    unlistenArm = await win.listen<OverlayArm>("overlay:arm", (ev) => {
      viewportW = window.innerWidth;
      viewportH = window.innerHeight;
      mode = "rect";
      resetSelection();
      arm = ev.payload;
    });
    unlistenDisarm = await win.listen("overlay:disarm", () => {
      arm = null;
      resetSelection();
    });
  })();

  return () => {
    window.removeEventListener("resize", onResize);
    window.removeEventListener("keydown", onKeyDown);
    unlistenArm?.();
    unlistenDisarm?.();
  };
});
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class="overlay-root"
  class:armed={arm !== null}
  onpointerdown={onPointerDown}
  onpointermove={onPointerMove}
  onpointerup={onPointerUp}
  oncontextmenu={(e) => {
    e.preventDefault();
    cancel();
  }}
>
  {#if arm}
    <img
      class="frozen-frame"
      src={arm.frameUrl}
      alt=""
      draggable="false"
      onload={(e) => arm && onFrameReady(e.currentTarget as HTMLImageElement, arm.epoch)}
    />

    <svg class="mask-svg" viewBox={`0 0 ${viewportW} ${viewportH}`}>
      <defs>
        <mask id="cutout">
          <rect x="0" y="0" width={viewportW} height={viewportH} fill="white" />
          {#if mode === "lasso" && lassoPath}
            <path d={lassoPath} fill="black" />
          {:else if activeRect}
            <rect
              x={activeRect.x}
              y={activeRect.y}
              width={activeRect.width}
              height={activeRect.height}
              rx="6"
              fill="black"
            />
          {/if}
        </mask>
        <linearGradient id="glow" x1="0%" y1="0%" x2="100%" y2="100%">
          <stop offset="0%" stop-color="#38bdf8" />
          <stop offset="100%" stop-color="#a855f7" />
        </linearGradient>
      </defs>

      <rect
        x="0"
        y="0"
        width={viewportW}
        height={viewportH}
        fill="rgba(8, 10, 15, 0.56)"
        mask="url(#cutout)"
      />

      {#if mode === "lasso" && lassoPath}
        <path
          d={lassoPath}
          fill="none"
          stroke="url(#glow)"
          stroke-width="2.5"
          stroke-linejoin="round"
          stroke-linecap="round"
        />
      {:else if activeRect && activeRect.width > 1 && activeRect.height > 1}
        <rect
          x={activeRect.x}
          y={activeRect.y}
          width={activeRect.width}
          height={activeRect.height}
          rx="6"
          fill="none"
          stroke="url(#glow)"
          stroke-width="2"
        />
      {/if}
    </svg>

    {#if activeRect && physDims && physDims.width > 0 && physDims.height > 0}
      <div
        class="size-pill"
        style={`left:${Math.max(8, activeRect.x)}px;top:${Math.max(8, activeRect.y - 28)}px`}
      >
        {physDims.width} × {physDims.height}
      </div>
    {/if}

    <div class="top-pill" data-ui>
      <button
        type="button"
        class:active={mode === "rect"}
        onclick={() => {
          mode = "rect";
          resetSelection();
        }}
      >
        Рамка
      </button>
      <button
        type="button"
        class:active={mode === "lasso"}
        onclick={() => {
          mode = "lasso";
          resetSelection();
        }}
      >
        Обводка (L)
      </button>
      <span class="hint">Esc — отмена</span>
    </div>

    {#if hasSelection}
      <div
        class="action-bar"
        data-ui
        bind:this={barEl}
        style={`left:${barPos.left}px;top:${barPos.top}px`}
      >
        {#each arm.actions as btn}
          <button type="button" onclick={() => submitAction(btn)}>
            <span>{btn.label}</span>
            {#if btn.shortcut}<kbd>{btn.shortcut}</kbd>{/if}
          </button>
        {/each}
      </div>
    {/if}
  {/if}
</div>

<style>
  :global(html),
  :global(body) {
    background: transparent !important;
    overflow: hidden;
  }
  .overlay-root {
    position: fixed;
    inset: 0;
    user-select: none;
    overflow: hidden;
    background: transparent;
  }
  .overlay-root.armed {
    cursor: crosshair;
  }
  .frozen-frame {
    position: fixed;
    inset: 0;
    width: 100vw;
    height: 100vh;
    object-fit: fill;
    pointer-events: none;
  }
  .mask-svg {
    position: fixed;
    inset: 0;
    width: 100vw;
    height: 100vh;
    pointer-events: none;
  }
  .top-pill {
    position: fixed;
    top: 14px;
    left: 50%;
    transform: translateX(-50%);
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 5px 8px;
    border-radius: 999px;
    background: rgba(15, 17, 23, 0.78);
    border: 1px solid rgba(255, 255, 255, 0.14);
    backdrop-filter: blur(16px);
    box-shadow: 0 8px 28px rgba(0, 0, 0, 0.45);
  }
  .top-pill button {
    border: 0;
    background: transparent;
    color: #c3c8d4;
    padding: 5px 11px;
    border-radius: 999px;
    font: inherit;
    font-size: 12px;
    cursor: pointer;
  }
  .top-pill button.active {
    background: rgba(138, 180, 255, 0.24);
    color: #ffffff;
  }
  .hint {
    color: #8f96a6;
    font-size: 11px;
    padding: 0 8px 0 4px;
  }
  .size-pill {
    position: fixed;
    padding: 2px 8px;
    border-radius: 6px;
    background: rgba(15, 17, 23, 0.85);
    border: 1px solid rgba(255, 255, 255, 0.14);
    color: #e8eaf0;
    font-size: 11px;
    font-variant-numeric: tabular-nums;
    pointer-events: none;
  }
  .action-bar {
    position: fixed;
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 6px 8px;
    border-radius: 14px;
    background: rgba(16, 19, 27, 0.86);
    border: 1px solid rgba(255, 255, 255, 0.16);
    backdrop-filter: blur(18px);
    box-shadow: 0 12px 36px rgba(0, 0, 0, 0.55);
  }
  .action-bar button {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 7px 11px;
    border-radius: 10px;
    border: 1px solid rgba(255, 255, 255, 0.08);
    background: rgba(255, 255, 255, 0.06);
    color: #f1f3f9;
    font: inherit;
    font-size: 13px;
    font-weight: 500;
    cursor: pointer;
    white-space: nowrap;
  }
  .action-bar button:hover {
    background: rgba(138, 180, 255, 0.24);
    border-color: rgba(138, 180, 255, 0.5);
  }
  .action-bar kbd {
    font-family: inherit;
    font-size: 10px;
    padding: 1px 5px;
    border-radius: 5px;
    background: rgba(255, 255, 255, 0.12);
    color: #b7bfd1;
  }
</style>
