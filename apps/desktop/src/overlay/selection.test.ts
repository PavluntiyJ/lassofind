import { describe, expect, it } from "vitest";
import type { ActionButton } from "$contracts";
import {
  appendLassoPoint,
  boundingCssRect,
  buildSelection,
  computeBarPosition,
  computeSizePillPosition,
  isUsableSelection,
  matchOverlayShortcut,
  moveCssRect,
  normalizeCssRect,
  resizeCssRect,
  toPhysicalRect,
} from "./selection";

const SAMPLE_ACTIONS: ActionButton[] = [
  { label: "Яндекс", action: { kind: "search", engineId: "yandex" }, shortcut: "1" },
  { label: "Bing", action: { kind: "search", engineId: "bing" }, shortcut: "2" },
  { label: "Копировать", action: { kind: "copy_image" }, shortcut: "C" },
  { label: "OCR", action: { kind: "ocr" }, shortcut: "T" },
  { label: "Перевести", action: { kind: "translate" }, shortcut: "R" },
];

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

  it("moves and clamps selection inside viewport", () => {
    const moved = moveCssRect({ x: 100, y: 100, width: 200, height: 120 }, 1200, -200, {
      width: 1280,
      height: 720,
    });
    expect(moved).toEqual({ x: 1080, y: 0, width: 200, height: 120 });
  });

  it("resizes from corners and edges while enforcing minimum size and viewport bounds", () => {
    const vp = { width: 1280, height: 720 };
    const origin = { x: 100, y: 100, width: 200, height: 120 };
    expect(resizeCssRect(origin, "nw", -20, -30, vp)).toEqual({
      x: 80,
      y: 70,
      width: 220,
      height: 150,
    });
    expect(resizeCssRect(origin, "se", 50, 40, vp)).toEqual({
      x: 100,
      y: 100,
      width: 250,
      height: 160,
    });
    // Collapsing past minimum size stops at 6 px.
    expect(resizeCssRect(origin, "w", 500, 0, vp)).toEqual({
      x: 294,
      y: 100,
      width: 6,
      height: 120,
    });
    // Expanding past right edge clamps to viewport width.
    expect(resizeCssRect(origin, "e", 2000, 0, vp)).toEqual({
      x: 100,
      y: 100,
      width: 1180,
      height: 120,
    });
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

  it("places action bar smartly (below, above, right/left of tall rect, avoiding top pill)", () => {
    const vp = { width: 1280, height: 720 };
    expect(computeBarPosition({ x: 200, y: 100, width: 200, height: 100 }, 320, 44, vp).top).toBe(
      212,
    );

    expect(computeBarPosition({ x: 200, y: 600, width: 200, height: 100 }, 320, 44, vp).top).toBe(
      544,
    );

    // Tall selection near center-top: neither below nor above fits cleanly; places to the right.
    const tall = computeBarPosition({ x: 480, y: 20, width: 240, height: 690 }, 320, 44, vp);
    expect(tall.left).toBe(732);

    // Size pill clamps inside right edge and avoids top capsule.
    const pill = computeSizePillPosition({ x: 1220, y: 300, width: 50, height: 50 }, 90, 24, vp);
    expect(pill.left).toBeLessThanOrEqual(1280 - 90 - 8);
  });

  it("matches layout-independent overlay shortcuts (Enter, Ctrl+C, Russian layout)", () => {
    const base = { ctrlKey: false, altKey: false, metaKey: false, shiftKey: false };
    expect(matchOverlayShortcut({ ...base, code: "Enter" }, SAMPLE_ACTIONS, true)).toEqual({
      kind: "action",
      action: { kind: "search", engineId: "yandex" },
    });
    expect(
      matchOverlayShortcut({ ...base, ctrlKey: true, code: "KeyC" }, SAMPLE_ACTIONS, true),
    ).toEqual({
      kind: "action",
      action: { kind: "copy_image" },
    });
    expect(matchOverlayShortcut({ ...base, code: "KeyT" }, SAMPLE_ACTIONS, true)).toEqual({
      kind: "action",
      action: { kind: "ocr" },
    });
    // Ctrl+R must not trigger Translate (avoids accidental reload confusion).
    expect(
      matchOverlayShortcut({ ...base, ctrlKey: true, code: "KeyR" }, SAMPLE_ACTIONS, true),
    ).toBeNull();
    // Ctrl+A selects all even with no prior selection.
    expect(
      matchOverlayShortcut({ ...base, ctrlKey: true, code: "KeyA" }, SAMPLE_ACTIONS, false),
    ).toEqual({ kind: "select-all" });
  });
});
