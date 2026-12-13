import type { PhysicalPoint, PhysicalRect } from "$contracts";

/**
 * The overlay window covers exactly one monitor. Pointer events arrive in CSS
 * (logical) pixels; the core works in physical pixels relative to the
 * monitor's frozen frame. `scale` is `window.devicePixelRatio`.
 */
export function toPhysical(x: number, y: number, scale: number): PhysicalPoint {
  return { x: Math.round(x * scale), y: Math.round(y * scale) };
}

/** Normalised rectangle from two drag corners (any direction). */
export function rectFromDrag(a: PhysicalPoint, b: PhysicalPoint): PhysicalRect {
  const x = Math.min(a.x, b.x);
  const y = Math.min(a.y, b.y);
  return { x, y, width: Math.abs(a.x - b.x), height: Math.abs(a.y - b.y) };
}
