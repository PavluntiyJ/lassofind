<script lang="ts">
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { onMount } from "svelte";
import type { ActionButton, ActionKind, OverlayArm, Settings } from "$contracts";
import { type AccentStatus, api } from "../lib/api";
import { resolveKeyCode } from "../lib/hotkey";
import { tr } from "../lib/i18n.svelte";
import { applyTheme } from "../lib/theme";
import {
  appendLassoPoints,
  boundingCssRect,
  buildSelection,
  type CssPoint,
  type CssRect,
  clampPoint,
  computeBarPosition,
  computeHandlePosition,
  computeSizePillPosition,
  dimPanels,
  exactViewport,
  isUsableSelection,
  matchOverlayShortcut,
  moveCssRect,
  normalizeCssRect,
  nudgeCssRect,
  pressesFocusedButton,
  type ResizeHandle,
  resizeCssRect,
  toPhysicalRect,
  translatePoints,
} from "./selection";

type Interaction =
  | { kind: "draw"; start: CssPoint; useLasso: boolean }
  | { kind: "move"; start: CssPoint; origin: CssRect; lasso: CssPoint[] }
  | { kind: "resize"; handle: ResizeHandle; start: CssPoint; origin: CssRect };

const HANDLES: { id: ResizeHandle; cursor: string }[] = [
  { id: "nw", cursor: "nwse-resize" },
  { id: "n", cursor: "ns-resize" },
  { id: "ne", cursor: "nesw-resize" },
  { id: "e", cursor: "ew-resize" },
  { id: "se", cursor: "nwse-resize" },
  { id: "s", cursor: "ns-resize" },
  { id: "sw", cursor: "nesw-resize" },
  { id: "w", cursor: "ew-resize" },
];

const win = getCurrentWebviewWindow();

let arm = $state<OverlayArm | null>(null);
let mode = $state<"rect" | "lasso">("rect");
let dragUsesLasso = $state(false);
let interaction = $state.raw<Interaction | null>(null);
let dragRect = $state<CssRect | null>(null);
let lassoPoints = $state.raw<CssPoint[]>([]);
let committedSelection = $state<{ rect: CssRect; mode: "rect" | "lasso" } | null>(null);

let frameSize = $state({ width: 1, height: 1 });
let viewportW = $state(typeof window !== "undefined" ? window.innerWidth : 1920);
let viewportH = $state(typeof window !== "undefined" ? window.innerHeight : 1080);

let barW = $state(420);
let barH = $state(44);
let sizePillW = $state(92);
let sizePillH = $state(24);
let submitting = $state(false);
let submitError = $state<string | null>(null);

const effectiveMode = $derived(
  interaction?.kind === "draw" && dragUsesLasso ? "lasso" : (committedSelection?.mode ?? mode),
);

const activeRect = $derived.by((): CssRect | null => {
  if (interaction?.kind === "draw") {
    return dragUsesLasso ? boundingCssRect(lassoPoints) : dragRect;
  }
  return dragRect ?? committedSelection?.rect ?? null;
});

const hasSelection = $derived(
  interaction === null && activeRect !== null && isUsableSelection(activeRect),
);

const pxScale = $derived({
  x: viewportW > 0 ? frameSize.width / viewportW : 1,
  y: viewportH > 0 ? frameSize.height / viewportH : 1,
});

const physDims = $derived.by(() => {
  if (!activeRect) return null;
  const r = toPhysicalRect(activeRect, { width: viewportW, height: viewportH }, frameSize);
  return { w: r.width, h: r.height };
});

const barPos = $derived.by(() => {
  if (!hasSelection || !activeRect) return null;
  return computeBarPosition(activeRect, barW, barH, { width: viewportW, height: viewportH });
});

const sizePillPos = $derived.by(() => {
  if (!activeRect || !physDims || physDims.w < 2 || physDims.h < 2) return null;
  const avoidBar = barPos ? { x: barPos.left, y: barPos.top, width: barW, height: barH } : null;
  return computeSizePillPosition(
    activeRect,
    sizePillW,
    sizePillH,
    { width: viewportW, height: viewportH },
    60,
    avoidBar,
  );
});

const lassoPath = $derived.by(() => {
  if (lassoPoints.length < 2) return "";
  const [first, ...rest] = lassoPoints;
  if (!first) return "";
  return (
    `M${first.x.toFixed(1)},${first.y.toFixed(1)} ` +
    rest.map((p) => `L${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(" ")
  );
});

const closedLassoPath = $derived(lassoPath ? `${lassoPath} Z` : "");

// Keep the rectangular drag path free of full-screen SVG rasterization.
const panels = $derived(dimPanels(activeRect, viewportW, viewportH));

const primaryAction = $derived.by((): ActionKind | null => {
  if (!arm) return null;
  const first = arm.actions.find((b) => b.action.kind === "search") ?? arm.actions[0];
  return first ? first.action : null;
});

function syncViewport() {
  const exact = exactViewport(
    { width: window.innerWidth, height: window.innerHeight },
    frameSize,
    window.devicePixelRatio,
  );
  viewportW = exact.width;
  viewportH = exact.height;
}

function clearSelectionState() {
  cancelDragFrame();
  interaction = null;
  dragUsesLasso = false;
  dragRect = null;
  lassoPoints = [];
  committedSelection = null;
  submitError = null;
}

function resetArmState() {
  arm = null;
  submitting = false;
  clearSelectionState();
}

function applyArmPayload(payload: OverlayArm) {
  resetArmState();
  mode = "rect";
  arm = payload;
  frameSize = { width: payload.monitor.bounds.width, height: payload.monitor.bounds.height };
  syncViewport();
}

async function cancel() {
  const epoch = arm?.epoch ?? 0;
  resetArmState();
  await api.overlayCancel(epoch);
}

async function submit(action: ActionKind) {
  if (!arm || !activeRect || !isUsableSelection(activeRect) || submitting) return;
  submitting = true;
  submitError = null;
  const sel = buildSelection(
    effectiveMode,
    activeRect,
    lassoPoints,
    { width: viewportW, height: viewportH },
    frameSize,
  );
  try {
    await api.overlaySubmit({
      epoch: arm.epoch,
      monitorId: arm.monitor.id,
      selection: sel,
      action,
    });
    resetArmState();
  } catch (e) {
    submitError = String(e);
    submitting = false;
  }
}

function onFrameReady(e: Event) {
  const img = e.currentTarget as HTMLImageElement;
  if (img.naturalWidth > 0 && img.naturalHeight > 0) {
    frameSize = { width: img.naturalWidth, height: img.naturalHeight };
  }
  syncViewport();
  if (arm) {
    void api.overlayReady(arm.epoch, win.label);
  }
}

function onFrameError() {
  if (arm) {
    void cancel();
  }
}

function pointFromEvent(e: PointerEvent): CssPoint {
  return clampPoint({ x: e.clientX, y: e.clientY }, { width: viewportW, height: viewportH });
}

/** Mouse clicks must not leave focus on a button, or Enter would press it again. */
function keepFocus(e: MouseEvent) {
  e.preventDefault();
}

function pointInsideRect(pt: CssPoint, r: CssRect): boolean {
  return pt.x >= r.x && pt.x <= r.x + r.width && pt.y >= r.y && pt.y <= r.y + r.height;
}

function beginHandleResize(handle: ResizeHandle, e: PointerEvent) {
  if (e.button !== 0 || !committedSelection || !arm) return;
  e.stopPropagation();
  e.preventDefault();
  void api.overlayActiveSelection(arm.epoch);
  (e.currentTarget as HTMLElement).setPointerCapture?.(e.pointerId);
  submitError = null;
  interaction = {
    kind: "resize",
    handle,
    start: pointFromEvent(e),
    origin: committedSelection.rect,
  };
  dragRect = committedSelection.rect;
}

function onPointerDown(e: PointerEvent) {
  if (e.button !== 0) return;
  if ((e.target as HTMLElement)?.closest("[data-ui]")) return;
  if (!arm) return;

  void api.overlayActiveSelection(arm.epoch);
  submitError = null;
  const pt = pointFromEvent(e);

  if (committedSelection && pointInsideRect(pt, committedSelection.rect)) {
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    interaction = {
      kind: "move",
      start: pt,
      origin: committedSelection.rect,
      lasso: lassoPoints,
    };
    dragRect = committedSelection.rect;
    return;
  }

  const useLasso = mode === "lasso" || e.shiftKey;
  committedSelection = null;
  dragUsesLasso = useLasso;
  (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);

  if (useLasso) {
    lassoPoints = [pt];
    dragRect = null;
  } else {
    lassoPoints = [];
    dragRect = { x: pt.x, y: pt.y, width: 0, height: 0 };
  }
  interaction = { kind: "draw", start: pt, useLasso };
}

let dragFrame: number | null = null;
let pendingPoints: CssPoint[] = [];

function cancelDragFrame() {
  if (dragFrame !== null) cancelAnimationFrame(dragFrame);
  dragFrame = null;
  pendingPoints = [];
}

function onPointerMove(e: PointerEvent) {
  if (!interaction) return;
  const pt = pointFromEvent(e);
  if (interaction.kind === "draw" && interaction.useLasso) pendingPoints.push(pt);
  else pendingPoints[0] = pt;
  if (dragFrame === null) dragFrame = requestAnimationFrame(flushDrag);
}

function flushDrag() {
  dragFrame = null;
  const points = pendingPoints;
  pendingPoints = [];
  const pt = points.at(-1);
  if (!interaction || !pt) return;
  const vp = { width: viewportW, height: viewportH };

  if (interaction.kind === "move") {
    const { origin, start, lasso } = interaction;
    dragRect = moveCssRect(origin, pt.x - start.x, pt.y - start.y, vp, pxScale);
    if (lasso.length)
      lassoPoints = translatePoints(lasso, dragRect.x - origin.x, dragRect.y - origin.y);
    return;
  }
  if (interaction.kind === "resize") {
    dragRect = resizeCssRect(
      interaction.origin,
      interaction.handle,
      pt.x - interaction.start.x,
      pt.y - interaction.start.y,
      vp,
      pxScale,
    );
    return;
  }
  if (interaction.useLasso) {
    lassoPoints = appendLassoPoints(lassoPoints, points);
  } else {
    dragRect = normalizeCssRect(interaction.start, pt);
  }
}

function finishPointerInteraction(e: PointerEvent) {
  if (!interaction) return;
  // A fast release may arrive before the first animation frame.
  if (dragFrame !== null) cancelAnimationFrame(dragFrame);
  if (e.type === "pointerup") pendingPoints.push(pointFromEvent(e));
  flushDrag();
  const current = interaction;
  try {
    (e.currentTarget as HTMLElement).releasePointerCapture?.(e.pointerId);
  } catch {
    // Capture may already be released on pointercancel.
  }
  interaction = null;

  if (current.kind === "move" || current.kind === "resize") {
    // Only rectangles have resize handles; a moved lasso keeps its outline.
    if (dragRect && committedSelection && isUsableSelection(dragRect)) {
      committedSelection = { rect: dragRect, mode: committedSelection.mode };
    }
    dragRect = null;
    return;
  }

  const finalRect = current.useLasso ? boundingCssRect(lassoPoints) : dragRect;
  const finalMode: "rect" | "lasso" =
    current.useLasso && lassoPoints.length >= 3 ? "lasso" : "rect";
  dragUsesLasso = false;
  dragRect = null;

  if (!finalRect || !isUsableSelection(finalRect)) {
    lassoPoints = [];
    committedSelection = null;
    return;
  }
  committedSelection = { rect: finalRect, mode: finalMode };
  if (finalMode === "rect") {
    lassoPoints = [];
  }
}

function onContextMenu(e: MouseEvent) {
  e.preventDefault();
  if (committedSelection || interaction) {
    clearSelectionState();
  } else {
    void cancel();
  }
}

function onKeyDown(e: KeyboardEvent) {
  if (!arm || pressesFocusedButton(e, e.target)) return;
  if (e.ctrlKey && resolveKeyCode(e) === "KeyR") {
    e.preventDefault();
    return;
  }
  const match = matchOverlayShortcut(e, arm.actions, hasSelection);
  if (!match) return;
  e.preventDefault();

  switch (match.kind) {
    case "cancel":
      void cancel();
      return;
    case "toggle-mode":
      mode = mode === "rect" ? "lasso" : "rect";
      return;
    case "select-all":
      cancelDragFrame();
      void api.overlayActiveSelection(arm.epoch);
      interaction = null;
      lassoPoints = [];
      dragRect = null;
      committedSelection = {
        rect: { x: 0, y: 0, width: viewportW, height: viewportH },
        mode: "rect",
      };
      return;
    case "nudge":
      if (committedSelection) {
        const from = committedSelection.rect;
        const vp = { width: viewportW, height: viewportH };
        const rect = nudgeCssRect(from, match.dx, match.dy, vp, pxScale);
        lassoPoints = translatePoints(lassoPoints, rect.x - from.x, rect.y - from.y);
        committedSelection = { rect, mode: committedSelection.mode };
      }
      return;
    case "action":
      void submit(match.action);
      return;
  }
}

function isPrimaryButton(btn: ActionButton): boolean {
  if (!primaryAction) return false;
  return JSON.stringify(btn.action) === JSON.stringify(primaryAction);
}

function isSecondarySeparator(btn: ActionButton, index: number, list: ActionButton[]): boolean {
  if (btn.action.kind === "search") return false;
  const prev = list[index - 1];
  return prev?.action.kind === "search";
}

function handleStyle(id: ResizeHandle, rect: CssRect): string {
  const { x, y } = computeHandlePosition(id, rect, { width: viewportW, height: viewportH });
  return `left:${x}px;top:${y}px;`;
}

onMount(() => {
  applyTheme("dark");
  let disposed = false;
  let theme: Settings["theme"] = "dark";
  let cachedStatus: AccentStatus | null = null;
  const syncTheme = () =>
    applyTheme(theme, {
      accentHex: cachedStatus?.accentHex ?? null,
      accentLightHex: cachedStatus?.accentLightHex ?? null,
    });
  // The accent colour can change in Windows between captures.
  const refreshAccent = async () => {
    const st = await api.accent().catch(() => null);
    if (disposed || !st) return;
    cachedStatus = st;
    syncTheme();
  };
  const unlisteners: (() => void)[] = [];

  window.addEventListener("resize", syncViewport);
  window.addEventListener("keydown", onKeyDown);

  void (async () => {
    try {
      const [s, st] = await Promise.all([api.settings(), api.accent().catch(() => null)]);
      if (!disposed) {
        cachedStatus = st;
        theme = s.theme;
        syncTheme();
      }
    } catch {
      // Fallback dark theme already applied.
    }

    const uSettings = await listen<Settings>("settings:changed", (ev) => {
      if (!disposed) {
        theme = ev.payload.theme;
        syncTheme();
      }
    });
    const uArm = await win.listen<OverlayArm>("overlay:arm", (ev) => {
      if (disposed) return;
      applyArmPayload(ev.payload);
      void refreshAccent();
    });
    const uDisarm = await win.listen("overlay:disarm", () => {
      if (!disposed) resetArmState();
    });
    const uClear = await win.listen("overlay:clear-selection", () => {
      if (!disposed) clearSelectionState();
    });

    if (disposed) {
      uSettings();
      uArm();
      uDisarm();
      uClear();
      return;
    }
    unlisteners.push(uSettings, uArm, uDisarm, uClear);

    const pending = await api.overlayMounted(win.label);
    if (!disposed && pending) {
      applyArmPayload(pending);
    }
  })();

  return () => {
    disposed = true;
    cancelDragFrame();
    window.removeEventListener("resize", syncViewport);
    window.removeEventListener("keydown", onKeyDown);
    for (const u of unlisteners) u();
  };
});
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div
  class="stage"
  class:armed={arm !== null}
  class:move-cursor={committedSelection !== null && !interaction}
  role="application"
  aria-label={tr("Screen area selection", "Выделение области экрана")}
  onpointerdown={onPointerDown}
  onpointermove={onPointerMove}
  onpointerup={finishPointerInteraction}
  onpointercancel={finishPointerInteraction}
  oncontextmenu={onContextMenu}
>
  {#if arm}
    <img
      class="frame"
      src={arm.frameUrl}
      alt=""
      draggable="false"
      onload={onFrameReady}
      onerror={onFrameError}
    />

    {#if effectiveMode === "lasso" && lassoPath}
      <svg class="dim-svg" width={viewportW} height={viewportH} aria-hidden="true">
        <path
          d={`M0 0H${viewportW}V${viewportH}H0Z${closedLassoPath}`}
          fill="rgba(0, 0, 0, 0.44)"
          fill-rule="evenodd"
        />
        <path
          d={interaction?.kind === "draw" ? lassoPath : closedLassoPath}
          fill="none"
          stroke="var(--accent)"
          stroke-width="2"
          stroke-linejoin="round"
        />
      </svg>
    {:else}
      {#each panels as panel}
        <div
          class="dim-panel"
          style:transform={`translate3d(${panel.x}px,${panel.y}px,0) scale(${panel.width},${panel.height})`}
        ></div>
      {/each}
      {#if activeRect && activeRect.width > 0 && activeRect.height > 0}
        <div
          class="rect-outline"
          style:transform={`translate3d(${activeRect.x}px,${activeRect.y}px,0)`}
          style:width={`${activeRect.width}px`}
          style:height={`${activeRect.height}px`}
        ></div>
      {/if}
    {/if}

    {#if hasSelection && effectiveMode === "rect" && activeRect}
      {#each HANDLES as h (h.id)}
        <button
          type="button"
          data-ui
          class="resize-handle"
          tabindex="-1"
          onmousedown={keepFocus}
          style={`${handleStyle(h.id, activeRect)}cursor:${h.cursor};`}
          aria-label={tr(`Resize (${h.id})`, `Изменить размер (${h.id})`)}
          onpointerdown={(e) => beginHandleResize(h.id, e)}
        ></button>
      {/each}
    {/if}

    <!-- Top Snipping Tool Acrylic Capsule -->
    <div class="top-capsule" data-ui role="toolbar" tabindex="-1" aria-label={tr("Selection mode", "Режим выделения")} onmousedown={keepFocus}>
      <button
        type="button"
        class="capsule-btn"
        class:active={mode === "rect"}
        aria-pressed={mode === "rect"}
        title={tr("Rectangle (L)", "Прямоугольная область (L)")}
        onclick={() => {
          mode = "rect";
          if (committedSelection) {
            committedSelection = { rect: committedSelection.rect, mode: "rect" };
            lassoPoints = [];
          }
        }}
      >
        <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
          <rect x="2.5" y="3" width="11" height="10" rx="1.5" stroke-dasharray="2.5 1.8" />
        </svg>
        <span>{tr("Rectangle", "Рамка")}</span>
      </button>
      <button
        type="button"
        class="capsule-btn"
        class:active={mode === "lasso"}
        aria-pressed={mode === "lasso"}
        title={tr("Freehand lasso (L or hold Shift)", "Произвольная обводка (L или удерживайте Shift)")}
        onclick={() => {
          mode = "lasso";
        }}
      >
        <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
          <path d="M5 12c-2.2-.8-3-3.2-2-5.4 1.2-2.6 4.4-3.7 7.1-2.6 2.5 1 3.4 3.7 2 5.9-1 1.6-3 2.3-4.8 1.9" stroke-linecap="round" />
          <circle cx="5.2" cy="12" r="1.4" />
        </svg>
        <span>{tr("Lasso", "Обводка")}</span>
      </button>
      <span class="capsule-sep" aria-hidden="true"></span>
      <button
        type="button"
        class="capsule-btn subtle"
        title={tr("Close the overlay (Esc)", "Закрыть оверлей (Esc)")}
        aria-label={tr("Close the overlay", "Закрыть оверлей")}
        onclick={() => void cancel()}
      >
        <kbd class="kbd-badge">Esc</kbd>
      </button>
    </div>

    {#if physDims && sizePillPos}
      <div
        class="size-pill"
        bind:clientWidth={sizePillW}
        bind:clientHeight={sizePillH}
        style:transform={`translate3d(${sizePillPos.left}px,${sizePillPos.top}px,0)`}
      >
        {physDims.w} × {physDims.h}
      </div>
    {/if}

    {#if submitError && barPos}
      <div
        class="error-pill"
        data-ui
        role="alert"
        style={`left:${barPos.left}px;top:${Math.max(12, barPos.top - 38)}px;`}
      >
        {submitError}
      </div>
    {/if}

    {#if barPos}
      <div
        class="action-bar"
        data-ui
        role="toolbar"
        tabindex="-1"
        aria-label={tr("Actions for the selection", "Действия с выделением")}
        onmousedown={keepFocus}
        bind:clientWidth={barW}
        bind:clientHeight={barH}
        style={`left:${barPos.left}px;top:${barPos.top}px;`}
      >
        {#each arm.actions as btn, idx (btn.label)}
          {#if isSecondarySeparator(btn, idx, arm.actions)}
            <span class="bar-divider" aria-hidden="true"></span>
          {/if}
          <button
            type="button"
            class="bar-btn"
            class:primary={isPrimaryButton(btn)}
            disabled={submitting}
            title={isPrimaryButton(btn) ? tr("Default action (Enter)", "Выполнить по умолчанию (Enter)") : btn.label}
            onclick={() => void submit(btn.action)}
          >
            {#if btn.action.kind === "copy_image"}
              <svg viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
                <rect x="5" y="4.5" width="8" height="9" rx="1.3" />
                <path d="M3.5 11V3.8A1.3 1.3 0 0 1 4.8 2.5H10" stroke-linecap="round" />
              </svg>
            {:else if btn.action.kind === "ocr"}
              <svg viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
                <path d="M3 4.5h10M8 4.5v7.5M5.5 12h5" stroke-linecap="round" />
              </svg>
            {:else if btn.action.kind === "translate"}
              <svg viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
                <path d="M2.5 4.5h6M5.5 3v1.5M4 4.5c.4 2.2 1.8 3.8 3.8 4.6M7 4.5c-.4 1.8-1.5 3.4-3.2 4.4" stroke-linecap="round" />
                <path d="m9.2 13 2.1-5 2.1 5M9.8 11.4h3" stroke-linecap="round" stroke-linejoin="round" />
              </svg>
            {:else}
              <svg viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
                <circle cx="7" cy="7" r="4" />
                <path d="m10.2 10.2 2.8 2.8" stroke-linecap="round" />
              </svg>
            {/if}
            <span>{btn.label}</span>
            {#if btn.shortcut}
              <kbd class="kbd-badge">{btn.shortcut}</kbd>
            {/if}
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

  .stage {
    position: fixed;
    inset: 0;
    overflow: hidden;
    user-select: none;
    cursor: crosshair;
  }

  .stage:not(.armed) {
    pointer-events: none;
  }

  .stage.move-cursor {
    cursor: move;
  }

  .frame {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: fill;
    will-change: transform;
    pointer-events: none;
  }

  .dim-panel,
  .rect-outline,
  .size-pill {
    position: absolute;
    top: 0;
    left: 0;
    pointer-events: none;
    will-change: transform;
  }

  .dim-panel {
    width: 1px;
    height: 1px;
    background: rgba(0, 0, 0, 0.44);
    transform-origin: 0 0;
  }

  .rect-outline {
    outline: 2px solid var(--accent);
    outline-offset: -1px;
    box-shadow: inset 0 0 0 2px rgba(255, 255, 255, 0.72);
  }

  .dim-svg {
    position: absolute;
    inset: 0;
    pointer-events: none;
  }

  .resize-handle {
    position: absolute;
    width: 10px;
    height: 10px;
    margin-left: -5px;
    margin-top: -5px;
    padding: 0;
    border-radius: 50%;
    background: #ffffff;
    border: 2px solid var(--accent);
    box-shadow: 0 1px 4px rgba(0, 0, 0, 0.45);
    z-index: 4;
  }

  .top-capsule {
    position: absolute;
    top: 14px;
    left: 50%;
    transform: translateX(-50%);
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 4px;
    border-radius: var(--radius-md);
    background: var(--acrylic-bg);
    border: 1px solid var(--acrylic-border);

    box-shadow: var(--shadow-flyout);
    z-index: 5;
  }

  .capsule-btn {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 32px;
    padding: 4px 11px 5px;
    border-radius: var(--radius-sm);
    border: 1px solid transparent;
    background: transparent;
    color: var(--fg-secondary);
    font-family: inherit;
    font-size: 14px;
    line-height: 20px;
    cursor: default;
    transition:
      background-color 120ms var(--ease-fluent),
      color 120ms var(--ease-fluent);
  }

  .capsule-btn:hover {
    color: var(--fg-primary);
    background: var(--subtle-hover);
  }

  .capsule-btn.active {
    background: var(--accent);
    color: var(--text-on-accent);
  }

  .capsule-btn.subtle {
    padding: 4px 6px;
  }

  .capsule-sep {
    width: 1px;
    height: 18px;
    background: var(--divider);
    margin: 0 2px;
  }

  .size-pill {
    padding: 3px 8px;
    border-radius: var(--radius-sm);
    background: var(--acrylic-bg);
    border: 1px solid var(--acrylic-border);
    color: var(--fg-primary);
    font-family: var(--font-mono);
    font-size: 12px;
    line-height: 16px;
    pointer-events: none;
    box-shadow: var(--shadow-tooltip);
    z-index: 4;
  }

  .error-pill {
    position: absolute;
    padding: 6px 10px;
    border-radius: var(--radius-sm);
    /* Opaque base: the screenshot below can be any colour. */
    background: linear-gradient(var(--error-bg), var(--error-bg)), var(--bg-solid);
    border: 1px solid var(--error-border);
    color: var(--error-fg);
    font-size: 12px;
    box-shadow: var(--shadow-tooltip);
    z-index: 6;
  }

  .action-bar {
    position: absolute;
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    max-width: calc(100vw - 24px);
    gap: 4px;
    padding: 5px;
    border-radius: var(--radius-md);
    background: var(--acrylic-bg);
    border: 1px solid var(--acrylic-border);
    backdrop-filter: blur(22px) saturate(1.25);
    box-shadow: var(--shadow-flyout);
    z-index: 5;
  }

  .bar-divider {
    width: 1px;
    height: 20px;
    background: var(--divider);
    margin: 0 3px;
  }

  .bar-btn {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 32px;
    padding: 4px 11px 5px;
    border-radius: var(--radius-sm);
    border: 1px solid transparent;
    background: transparent;
    color: var(--fg-primary);
    font-family: inherit;
    font-size: 14px;
    line-height: 20px;
    cursor: default;
    white-space: nowrap;
    transition:
      background-color 120ms var(--ease-fluent),
      transform 100ms var(--ease-fluent);
  }

  .bar-btn:hover:not(:disabled) {
    background: var(--subtle-hover);
  }

  .bar-btn.primary {
    background: var(--accent);
    color: var(--text-on-accent);
  }

  .bar-btn.primary:hover:not(:disabled) {
    background: color-mix(in srgb, var(--accent) 90%, transparent);
  }

  @media (forced-colors: active) {
    .capsule-btn.active,
    .bar-btn.primary {
      forced-color-adjust: none;
      background: Highlight;
      color: HighlightText;
    }
  }

  .bar-btn:disabled {
    opacity: 0.45;
    cursor: default;
  }
</style>
