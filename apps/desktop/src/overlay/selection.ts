import type { PhysicalPoint, PhysicalRect, Selection } from "$contracts";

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

export interface BarPosition {
  left: number;
  top: number;
}

const MIN_SELECTION_CSS = 6;
const LASSO_MIN_STEP_SQ = 16; // 4 px distance squared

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

export function appendLassoPoint(points: CssPoint[], next: CssPoint): CssPoint[] {
  const last = points[points.length - 1];
  if (!last) return [next];
  const dx = next.x - last.x;
  const dy = next.y - last.y;
  if (dx * dx + dy * dy < LASSO_MIN_STEP_SQ) return points;
  return [...points, next];
}

function clamp(v: number, min: number, max: number): number {
  return Math.min(Math.max(v, min), max);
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

export function computeBarPosition(
  rect: CssRect,
  barWidth: number,
  barHeight: number,
  viewport: ViewportSize,
): BarPosition {
  const margin = 12;
  const centerX = rect.x + rect.width / 2;
  const maxLeft = Math.max(margin, viewport.width - barWidth - margin);
  const left = clamp(Math.round(centerX - barWidth / 2), margin, maxLeft);

  const belowTop = rect.y + rect.height + margin;
  const aboveTop = rect.y - barHeight - margin;
  let top = belowTop;
  if (belowTop + barHeight + margin > viewport.height) {
    top = aboveTop >= margin ? aboveTop : Math.max(margin, viewport.height - barHeight - margin);
  }
  return { left, top: Math.round(top) };
}
