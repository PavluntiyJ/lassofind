import { describe, expect, it } from "vitest";
import {
  appendLassoPoint,
  boundingCssRect,
  buildSelection,
  computeBarPosition,
  isUsableSelection,
  normalizeCssRect,
  toPhysicalRect,
} from "./selection";

describe("overlay selection math", () => {
  it("normalizes reverse drag coordinates and checks minimum size", () => {
    const r = normalizeCssRect({ x: 300, y: 200 }, { x: 100, y: 80 });
    expect(r).toEqual({ x: 100, y: 80, width: 200, height: 120 });
    expect(isUsableSelection(r)).toBe(true);
    expect(isUsableSelection({ x: 0, y: 0, width: 3, height: 20 })).toBe(false);
  });

  it("maps CSS coordinates to physical frame coordinates without fractional drift", () => {
    const phys = toPhysicalRect(
      { x: 100, y: 200, width: 300, height: 150 },
      { width: 1280, height: 720 },
      { width: 1920, height: 1080 },
    );
    expect(phys).toEqual({ x: 150, y: 300, width: 450, height: 225 });
  });

  it("simplifies dense lasso points and computes bounding rect", () => {
    let pts = appendLassoPoint([], { x: 10, y: 10 });
    pts = appendLassoPoint(pts, { x: 11, y: 11 }); // skipped (< 4 px)
    pts = appendLassoPoint(pts, { x: 40, y: 10 });
    pts = appendLassoPoint(pts, { x: 25, y: 50 });
    expect(pts).toHaveLength(3);
    expect(boundingCssRect(pts)).toEqual({ x: 10, y: 10, width: 30, height: 40 });

    const sel = buildSelection(
      "lasso",
      boundingCssRect(pts),
      pts,
      { width: 100, height: 100 },
      { width: 200, height: 200 },
    );
    expect(sel.kind).toBe("lasso");
    if (sel.kind === "lasso") {
      expect(sel.points[1]).toEqual({ x: 80, y: 20 });
    }
  });

  it("flips floating action bar above selection near bottom edge", () => {
    const below = computeBarPosition({ x: 200, y: 100, width: 200, height: 100 }, 320, 44, {
      width: 1280,
      height: 720,
    });
    expect(below.top).toBe(212);

    const flipped = computeBarPosition({ x: 200, y: 600, width: 200, height: 100 }, 320, 44, {
      width: 1280,
      height: 720,
    });
    expect(flipped.top).toBe(544);
  });
});
