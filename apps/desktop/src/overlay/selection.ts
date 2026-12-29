import type { ActionButton, ActionKind, PhysicalPoint, PhysicalRect, Selection } from "$contracts";
import { resolveKeyCode } from "../lib/hotkey";

export interface CssRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface CssPoint {
  x: number;
  y: number;
}

export interface ViewportSize {
  width: number;
  height: number;
}

/** Partition the dimmed area into non-overlapping solid compositor layers. */
export function dimPanels(rect: CssRect | null, width: number, height: number): CssRect[] {
  const r = rect ? clampRect(rect, { width, height }) : { x: 0, y: 0, width: 0, height: 0 };
  const right = r.x + r.width;
  const bottom = r.y + r.height;
  return [
    { x: 0, y: 0, width, height: r.y },
    { x: 0, y: bottom, width, height: height - bottom },
    { x: 0, y: r.y, width: r.x, height: r.height },
    { x: right, y: r.y, width: width - right, height: r.height },
  ];
}

export interface BarPosition {
  left: number;
  top: number;
}

export type ResizeHandle = "n" | "s" | "e" | "w" | "nw" | "ne" | "sw" | "se";
export type HandleKind = "move" | ResizeHandle;

export interface ShortcutKeyLike {
  code: string;
  key?: string;
  ctrlKey: boolean;
  altKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
}

export type OverlayShortcutMatch =
  | { kind: "cancel" }
  | { kind: "toggle-mode" }
  | { kind: "select-all" }
  | { kind: "nudge"; dx: number; dy: number }
  | { kind: "action"; action: ActionKind };

const MIN_SELECTION_CSS = 6;
const LASSO_MIN_STEP_SQ = 16; // 4 px distance squared

function clamp(v: number, min: number, max: number): number {
  return Math.min(Math.max(v, min), max);
}

export function clampPoint(point: CssPoint, viewport: ViewportSize): CssPoint {
  return {
    x: clamp(point.x, 0, Math.max(0, viewport.width)),
    y: clamp(point.y, 0, Math.max(0, viewport.height)),
  };
}

/** Physical pixels per CSS pixel on each axis. */
export interface PixelScale {
  x: number;
  y: number;
}

const UNIT_SCALE: PixelScale = { x: 1, y: 1 };

/** Nearest CSS coordinate that falls on a physical pixel edge. */
function snap(v: number, scale: number): number {
  return Math.round(v * scale) / scale;
}

/**
 * Exact CSS size of a window covering `frame`. `innerWidth` is rounded to an
 * integer (1707 instead of 1706.67 at 150 %), which drifts across the screen.
 */
export function exactViewport(inner: ViewportSize, frame: ViewportSize, dpr: number): ViewportSize {
  const exact = (rounded: number, physical: number) => {
    const size = dpr > 0 ? physical / dpr : rounded;
    return Math.abs(size - rounded) <= 1 ? size : rounded;
  };
  return { width: exact(inner.width, frame.width), height: exact(inner.height, frame.height) };
}

export function translatePoints(points: CssPoint[], dx: number, dy: number): CssPoint[] {
  return points.map((p) => ({ x: p.x + dx, y: p.y + dy }));
}

export function normalizeCssRect(a: CssPoint, b: CssPoint): CssRect {
  const x = Math.min(a.x, b.x);
  const y = Math.min(a.y, b.y);
  return {
    x,
    y,
    width: Math.abs(a.x - b.x),
    height: Math.abs(a.y - b.y),
  };
}

export function clampRect(rect: CssRect, viewport: ViewportSize): CssRect {
  const x0 = clamp(rect.x, 0, Math.max(0, viewport.width));
  const y0 = clamp(rect.y, 0, Math.max(0, viewport.height));
  const x1 = clamp(rect.x + rect.width, x0, Math.max(0, viewport.width));
  const y1 = clamp(rect.y + rect.height, y0, Math.max(0, viewport.height));
  return { x: x0, y: y0, width: x1 - x0, height: y1 - y0 };
}

export function moveCssRect(
  origin: CssRect,
  dx: number,
  dy: number,
  viewport: ViewportSize,
  scale: PixelScale = UNIT_SCALE,
): CssRect {
  const width = Math.min(origin.width, Math.max(0, viewport.width));
  const height = Math.min(origin.height, Math.max(0, viewport.height));
  const maxX = Math.max(0, viewport.width - width);
  const maxY = Math.max(0, viewport.height - height);
  return {
    x: clamp(snap(origin.x + dx, scale.x), 0, maxX),
    y: clamp(snap(origin.y + dy, scale.y), 0, maxY),
    width,
    height,
  };
}

/** Moves by `dx`/`dy` physical pixels. */
export function nudgeCssRect(
  rect: CssRect,
  dx: number,
  dy: number,
  viewport: ViewportSize,
  scale: PixelScale = UNIT_SCALE,
): CssRect {
  return moveCssRect(rect, dx / scale.x, dy / scale.y, viewport, scale);
}

export function resizeCssRect(
  origin: CssRect,
  handle: ResizeHandle,
  dx: number,
  dy: number,
  viewport: ViewportSize,
  scale: PixelScale = UNIT_SCALE,
): CssRect {
  let left = origin.x;
  let top = origin.y;
  let right = origin.x + origin.width;
  let bottom = origin.y + origin.height;

  if (handle.includes("w")) {
    left = clamp(snap(origin.x + dx, scale.x), 0, right - MIN_SELECTION_CSS);
  }
  if (handle.includes("e")) {
    right = clamp(
      snap(origin.x + origin.width + dx, scale.x),
      left + MIN_SELECTION_CSS,
      viewport.width,
    );
  }
  if (handle.includes("n")) {
    top = clamp(snap(origin.y + dy, scale.y), 0, bottom - MIN_SELECTION_CSS);
  }
  if (handle.includes("s")) {
    bottom = clamp(
      snap(origin.y + origin.height + dy, scale.y),
      top + MIN_SELECTION_CSS,
      viewport.height,
    );
  }

  return { x: left, y: top, width: right - left, height: bottom - top };
}

export function boundingCssRect(points: CssPoint[]): CssRect {
  const first = points[0];
  if (!first) {
    return { x: 0, y: 0, width: 0, height: 0 };
  }
  let minX = first.x;
  let minY = first.y;
  let maxX = first.x;
  let maxY = first.y;
  for (const p of points) {
    if (p.x < minX) minX = p.x;
    if (p.y < minY) minY = p.y;
    if (p.x > maxX) maxX = p.x;
    if (p.y > maxY) maxY = p.y;
  }
  return {
    x: minX,
    y: minY,
    width: maxX - minX,
    height: maxY - minY,
  };
}

export function isUsableSelection(rect: CssRect): boolean {
  return rect.width >= MIN_SELECTION_CSS && rect.height >= MIN_SELECTION_CSS;
}

/** Preserve every useful sample, copying the existing path at most once per frame. */
export function appendLassoPoints(points: CssPoint[], samples: CssPoint[]): CssPoint[] {
  let result = points;
  for (const next of samples) {
    const last = result.at(-1);
    if (last) {
      const dx = next.x - last.x;
      const dy = next.y - last.y;
      if (dx * dx + dy * dy < LASSO_MIN_STEP_SQ) continue;
    }
    if (result === points) result = points.slice();
    result.push(next);
  }
  return result;
}

export function toFramePhysicalPoint(
  point: CssPoint,
  viewport: ViewportSize,
  frameSize: ViewportSize,
): PhysicalPoint {
  const sx = viewport.width > 0 ? frameSize.width / viewport.width : 1;
  const sy = viewport.height > 0 ? frameSize.height / viewport.height : 1;
  return {
    x: clamp(Math.round(point.x * sx), 0, frameSize.width),
    y: clamp(Math.round(point.y * sy), 0, frameSize.height),
  };
}

export function toPhysicalRect(
  rect: CssRect,
  viewport: ViewportSize,
  frameSize: ViewportSize,
): PhysicalRect {
  const tl = toFramePhysicalPoint({ x: rect.x, y: rect.y }, viewport, frameSize);
  const br = toFramePhysicalPoint(
    { x: rect.x + rect.width, y: rect.y + rect.height },
    viewport,
    frameSize,
  );
  return {
    x: tl.x,
    y: tl.y,
    width: Math.max(0, br.x - tl.x),
    height: Math.max(0, br.y - tl.y),
  };
}

export function buildSelection(
  mode: "rect" | "lasso",
  rect: CssRect,
  lassoPoints: CssPoint[],
  viewport: ViewportSize,
  frameSize: ViewportSize,
): Selection {
  if (mode === "lasso" && lassoPoints.length >= 3) {
    return {
      kind: "lasso",
      points: lassoPoints.map((p) => toFramePhysicalPoint(p, viewport, frameSize)),
    };
  }
  return {
    kind: "rect",
    rect: toPhysicalRect(rect, viewport, frameSize),
  };
}

function rectsOverlap(a: CssRect, b: CssRect): boolean {
  return a.x < b.x + b.width && a.x + a.width > b.x && a.y < b.y + b.height && a.y + a.height > b.y;
}

function topPillAvoidRect(viewport: ViewportSize, topSafeZoneHeight: number): CssRect {
  const pillHalf = 140;
  const cx = viewport.width / 2;
  return {
    x: Math.max(0, cx - pillHalf),
    y: 0,
    width: Math.min(viewport.width, pillHalf * 2),
    height: topSafeZoneHeight,
  };
}

export function computeBarPosition(
  rect: CssRect,
  barWidth: number,
  barHeight: number,
  viewport: ViewportSize,
  topSafeZoneHeight = 60,
): BarPosition {
  const margin = 12;
  const centerX = rect.x + rect.width / 2;
  const maxLeft = Math.max(margin, viewport.width - barWidth - margin);
  const centeredLeft = clamp(Math.round(centerX - barWidth / 2), margin, maxLeft);
  const pillZone = topPillAvoidRect(viewport, topSafeZoneHeight);

  const fitsOutsideTop = (left: number, top: number) =>
    left >= margin &&
    left + barWidth + margin <= viewport.width &&
    top >= margin &&
    top + barHeight + margin <= viewport.height &&
    !rectsOverlap({ x: left, y: top, width: barWidth, height: barHeight }, pillZone);

  // 1. Below selection
  const belowTop = Math.round(rect.y + rect.height + margin);
  if (fitsOutsideTop(centeredLeft, belowTop)) {
    return { left: centeredLeft, top: belowTop };
  }

  // 2. Above selection (staying clear of the top capsule)
  const aboveTop = Math.round(rect.y - barHeight - margin);
  if (fitsOutsideTop(centeredLeft, aboveTop)) {
    return { left: centeredLeft, top: aboveTop };
  }

  // 3. Right or left of tall selections
  const midTop = Math.round(
    clamp(
      rect.y + rect.height / 2 - barHeight / 2,
      margin,
      Math.max(margin, viewport.height - barHeight - margin),
    ),
  );
  const rightLeft = Math.round(rect.x + rect.width + margin);
  if (
    fitsOutsideTop(rightLeft, midTop) &&
    !rectsOverlap({ x: rightLeft, y: midTop, width: barWidth, height: barHeight }, rect)
  ) {
    return { left: rightLeft, top: midTop };
  }
  const leftLeft = Math.round(rect.x - barWidth - margin);
  if (
    fitsOutsideTop(leftLeft, midTop) &&
    !rectsOverlap({ x: leftLeft, y: midTop, width: barWidth, height: barHeight }, rect)
  ) {
    return { left: leftLeft, top: midTop };
  }

  // 4. Fallback inside bottom edge (never colliding with top capsule)
  const fallbackTop = Math.round(
    clamp(
      viewport.height - barHeight - margin,
      topSafeZoneHeight + 4,
      Math.max(margin, viewport.height - barHeight - margin),
    ),
  );
  return { left: centeredLeft, top: fallbackTop };
}

export function computeSizePillPosition(
  rect: CssRect,
  pillWidth: number,
  pillHeight: number,
  viewport: ViewportSize,
  topSafeZoneHeight = 60,
  avoidRect?: CssRect | null,
): BarPosition {
  const margin = 8;
  const maxLeft = Math.max(margin, viewport.width - pillWidth - margin);
  const maxTop = Math.max(margin, viewport.height - pillHeight - margin);
  const left = Math.round(clamp(rect.x, margin, maxLeft));
  const insideLeft = Math.round(clamp(rect.x + margin, margin, maxLeft));
  const pillZone = topPillAvoidRect(viewport, topSafeZoneHeight);
  const paddedAvoid: CssRect | null = avoidRect
    ? {
        x: avoidRect.x - 4,
        y: avoidRect.y - 4,
        width: avoidRect.width + 8,
        height: avoidRect.height + 8,
      }
    : null;

  const fits = (candLeft: number, candTop: number) => {
    const box = { x: candLeft, y: candTop, width: pillWidth, height: pillHeight };
    return (
      candLeft >= margin &&
      candLeft + pillWidth + margin <= viewport.width &&
      candTop >= margin &&
      candTop + pillHeight + margin <= viewport.height &&
      !rectsOverlap(box, pillZone) &&
      (!paddedAvoid || !rectsOverlap(box, paddedAvoid))
    );
  };

  // 1. Above selection
  const preferredTop = Math.round(rect.y - pillHeight - margin);
  if (fits(left, preferredTop)) {
    return { left, top: preferredTop };
  }

  // 2. Below selection
  const belowTop = Math.round(rect.y + rect.height + margin);
  if (fits(left, belowTop)) {
    return { left, top: belowTop };
  }

  // 3. Above action bar when action bar itself sits above the selection (e.g. near bottom edge)
  if (avoidRect) {
    const aboveBarTop = Math.round(avoidRect.y - pillHeight - margin);
    const aboveBarBox = { x: left, y: aboveBarTop, width: pillWidth, height: pillHeight };
    if (fits(left, aboveBarTop) && !rectsOverlap(aboveBarBox, rect)) {
      return { left, top: aboveBarTop };
    }
  }

  // 4. Inside top-left of selection
  const insideTop = Math.round(clamp(rect.y + margin, margin, maxTop));
  if (fits(insideLeft, insideTop)) {
    return { left: insideLeft, top: insideTop };
  }

  // 5. Inside bottom-left of selection
  const insideBottom = Math.round(
    clamp(rect.y + rect.height - pillHeight - margin, margin, maxTop),
  );
  if (fits(insideLeft, insideBottom)) {
    return { left: insideLeft, top: insideBottom };
  }

  return { left, top: insideTop };
}

export const HANDLE_VISUAL_INSET = 6;

export function computeHandlePosition(
  handle: ResizeHandle,
  rect: CssRect,
  viewport: ViewportSize,
  inset = HANDLE_VISUAL_INSET,
): CssPoint {
  const cx = rect.x + rect.width / 2;
  const cy = rect.y + rect.height / 2;
  const raw: Record<ResizeHandle, [number, number]> = {
    nw: [rect.x, rect.y],
    n: [cx, rect.y],
    ne: [rect.x + rect.width, rect.y],
    e: [rect.x + rect.width, cy],
    se: [rect.x + rect.width, rect.y + rect.height],
    s: [cx, rect.y + rect.height],
    sw: [rect.x, rect.y + rect.height],
    w: [rect.x, cy],
  };
  const [rawX, rawY] = raw[handle];
  const x =
    viewport.width >= inset * 2 ? clamp(rawX, inset, viewport.width - inset) : viewport.width / 2;
  const y =
    viewport.height >= inset * 2
      ? clamp(rawY, inset, viewport.height - inset)
      : viewport.height / 2;
  return { x, y };
}

/** Enter and Space on a focused button must press it, not run the default search. */
export function pressesFocusedButton(e: ShortcutKeyLike, target: EventTarget | null): boolean {
  const code = resolveKeyCode(e);
  if (code !== "Enter" && code !== "NumpadEnter" && code !== "Space") return false;
  return (target as Element | null)?.closest?.("button") != null;
}

export function matchOverlayShortcut(
  e: ShortcutKeyLike,
  actions: ActionButton[],
  hasSelection: boolean,
): OverlayShortcutMatch | null {
  const code = resolveKeyCode(e);
  if (code === "Escape") {
    return { kind: "cancel" };
  }

  const anyMetaAlt = e.altKey || e.metaKey;
  if (anyMetaAlt) {
    return null;
  }

  if (e.ctrlKey) {
    if (code === "KeyA") {
      return { kind: "select-all" };
    }
    if (code === "KeyC" && hasSelection) {
      return { kind: "action", action: { kind: "copy_image" } };
    }
    return null;
  }

  if (code === "KeyL" && !e.shiftKey) {
    return { kind: "toggle-mode" };
  }

  if (!hasSelection) {
    return null;
  }

  const step = e.shiftKey ? 10 : 1;
  switch (code) {
    case "ArrowLeft":
      return { kind: "nudge", dx: -step, dy: 0 };
    case "ArrowRight":
      return { kind: "nudge", dx: step, dy: 0 };
    case "ArrowUp":
      return { kind: "nudge", dx: 0, dy: -step };
    case "ArrowDown":
      return { kind: "nudge", dx: 0, dy: step };
    case "Enter":
    case "NumpadEnter": {
      const primary = actions.find((b) => b.action.kind === "search") ?? actions[0];
      return primary ? { kind: "action", action: primary.action } : null;
    }
    default:
      break;
  }

  if (e.shiftKey) {
    return null;
  }

  let shortcut: string | null = null;
  if (/^Digit[1-9]$/.test(code)) {
    shortcut = code.slice(5);
  } else if (/^Numpad[1-9]$/.test(code)) {
    shortcut = code.slice(6);
  } else if (code === "KeyC") {
    shortcut = "C";
  } else if (code === "KeyT") {
    shortcut = "T";
  } else if (code === "KeyR") {
    shortcut = "R";
  }
  if (!shortcut) {
    return null;
  }
  const hit = actions.find((btn) => btn.shortcut?.toUpperCase() === shortcut);
  return hit ? { kind: "action", action: hit.action } : null;
}
