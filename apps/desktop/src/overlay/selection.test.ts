import { describe, expect, it } from "vitest";
import type { ActionButton } from "$contracts";
import {
  appendLassoPoints,
  boundingCssRect,
  buildSelection,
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
  resizeCssRect,
  toPhysicalRect,
  translatePoints,
} from "./selection";

const SAMPLE_ACTIONS: ActionButton[] = [
  { label: "Yandex", action: { kind: "search", engineId: "yandex" }, shortcut: "1" },
  { label: "Bing", action: { kind: "search", engineId: "bing" }, shortcut: "2" },
  { label: "Copy", action: { kind: "copy_image" }, shortcut: "C" },
  { label: "OCR", action: { kind: "ocr" }, shortcut: "T" },
  { label: "Translate", action: { kind: "translate" }, shortcut: "R" },
];

describe("overlay selection math", () => {
  it("dims each pixel outside the rectangle once, including at the screen edges", () => {
    for (const rect of [
      null,
      { x: 2, y: 1, width: 5, height: 3 },
      { x: 0, y: 0, width: 8, height: 6 },
    ]) {
      const panels = dimPanels(rect, 8, 6);
      expect(panels).toHaveLength(4);
      for (let y = 0; y < 6; y++) {
        for (let x = 0; x < 8; x++) {
          const inside = (r: (typeof panels)[number]) =>
            x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height;
          expect(panels.filter(inside)).toHaveLength(rect && inside(rect) ? 0 : 1);
        }
      }
    }
  });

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

  it("nudges and resizes by single physical pixels at 150 % scale", () => {
    const frame = { width: 2560, height: 1440 };
    const vp = exactViewport({ width: 1707, height: 960 }, frame, 1.5);
    expect(vp.width).toBeCloseTo(2560 / 1.5, 6);
    const scale = { x: 1.5, y: 1.5 };
    let r = { x: 100, y: 100, width: 200, height: 100 };
    const seen: number[] = [];
    for (let i = 0; i < 4; i++) {
      seen.push(toPhysicalRect(r, vp, frame).x);
      r = nudgeCssRect(r, 1, 0, vp, scale);
    }
    expect(seen).toEqual([150, 151, 152, 153]);
    const wider = resizeCssRect(r, "e", 1 / 1.5, 0, vp, scale);
    expect(toPhysicalRect(wider, vp, frame).width).toBe(301);
  });

  it("falls back to the reported viewport when the scale does not match the frame", () => {
    const inner = { width: 1280, height: 720 };
    expect(exactViewport(inner, { width: 2560, height: 1440 }, 1)).toEqual(inner);
  });

  it("moves a lasso outline without changing its shape", () => {
    const pts = [
      { x: 0, y: 0 },
      { x: 10, y: 5 },
    ];
    expect(translatePoints(pts, 3, -1)).toEqual([
      { x: 3, y: -1 },
      { x: 13, y: 4 },
    ]);
  });

  it("leaves Enter and Space to the focused button", () => {
    const base = { ctrlKey: false, altKey: false, metaKey: false, shiftKey: false };
    const button = { closest: () => ({}) } as unknown as EventTarget;
    const page = { closest: () => null } as unknown as EventTarget;
    expect(pressesFocusedButton({ ...base, code: "Enter" }, button)).toBe(true);
    expect(pressesFocusedButton({ ...base, code: "Enter" }, page)).toBe(false);
    expect(pressesFocusedButton({ ...base, code: "Escape" }, button)).toBe(false);
    expect(pressesFocusedButton({ ...base, code: "KeyT" }, button)).toBe(false);
  });

  it("simplifies dense lasso points and computes bounding rect", () => {
    const previous = appendLassoPoints([], [{ x: 10, y: 10 }]);
    expect(appendLassoPoints(previous, [{ x: 11, y: 11 }])).toBe(previous);
    const pts = appendLassoPoints(previous, [
      { x: 11, y: 11 },
      { x: 40, y: 10 },
      { x: 41, y: 11 },
      { x: 25, y: 50 },
    ]);
    expect(previous).toHaveLength(1);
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

  it("matches synthetic shortcuts with empty e.code in EN and RU layouts", () => {
    const base = { code: "", ctrlKey: false, altKey: false, metaKey: false, shiftKey: false };
    expect(matchOverlayShortcut({ ...base, key: "Escape" }, SAMPLE_ACTIONS, false)).toEqual({
      kind: "cancel",
    });
    expect(matchOverlayShortcut({ ...base, key: "Enter" }, SAMPLE_ACTIONS, true)).toEqual({
      kind: "action",
      action: { kind: "search", engineId: "yandex" },
    });
    expect(matchOverlayShortcut({ ...base, key: "ArrowRight" }, SAMPLE_ACTIONS, true)).toEqual({
      kind: "nudge",
      dx: 1,
      dy: 0,
    });
    expect(
      matchOverlayShortcut({ ...base, shiftKey: true, key: "ArrowUp" }, SAMPLE_ACTIONS, true),
    ).toEqual({
      kind: "nudge",
      dx: 0,
      dy: -10,
    });
    expect(matchOverlayShortcut({ ...base, key: "с" }, SAMPLE_ACTIONS, true)).toEqual({
      kind: "action",
      action: { kind: "copy_image" },
    });
    expect(
      matchOverlayShortcut({ ...base, ctrlKey: true, key: "c" }, SAMPLE_ACTIONS, true),
    ).toEqual({
      kind: "action",
      action: { kind: "copy_image" },
    });
    expect(matchOverlayShortcut({ ...base, key: "е" }, SAMPLE_ACTIONS, true)).toEqual({
      kind: "action",
      action: { kind: "ocr" },
    });
    expect(matchOverlayShortcut({ ...base, key: "к" }, SAMPLE_ACTIONS, true)).toEqual({
      kind: "action",
      action: { kind: "translate" },
    });
    expect(matchOverlayShortcut({ ...base, key: "д" }, SAMPLE_ACTIONS, false)).toEqual({
      kind: "toggle-mode",
    });
    expect(
      matchOverlayShortcut({ ...base, ctrlKey: true, key: "ф" }, SAMPLE_ACTIONS, false),
    ).toEqual({
      kind: "select-all",
    });
    expect(matchOverlayShortcut({ ...base, key: "2" }, SAMPLE_ACTIONS, true)).toEqual({
      kind: "action",
      action: { kind: "search", engineId: "bing" },
    });
  });

  it("clamps resize handles inside viewport boundaries so circles never clip", () => {
    const vp = { width: 1920, height: 1080 };
    // Interior rect retains exact coordinates.
    expect(computeHandlePosition("nw", { x: 100, y: 100, width: 200, height: 120 }, vp)).toEqual({
      x: 100,
      y: 100,
    });
    expect(computeHandlePosition("se", { x: 100, y: 100, width: 200, height: 120 }, vp)).toEqual({
      x: 300,
      y: 220,
    });

    // Top-right edge rect clamps inside [6, viewport - 6].
    const topRight = { x: 1700, y: 0, width: 220, height: 100 };
    expect(computeHandlePosition("ne", topRight, vp)).toEqual({ x: 1914, y: 6 });
    expect(computeHandlePosition("n", topRight, vp)).toEqual({ x: 1810, y: 6 });
    expect(computeHandlePosition("e", topRight, vp)).toEqual({ x: 1914, y: 50 });

    // Bottom-right edge rect clamps bottom handles.
    const bottomRight = { x: 1700, y: 980, width: 220, height: 100 };
    expect(computeHandlePosition("se", bottomRight, vp)).toEqual({ x: 1914, y: 1074 });
    expect(computeHandlePosition("s", bottomRight, vp)).toEqual({ x: 1810, y: 1074 });

    // Full-screen selection (Ctrl+A) keeps all 8 handles completely inside viewport.
    const full = { x: 0, y: 0, width: 1920, height: 1080 };
    expect(computeHandlePosition("nw", full, vp)).toEqual({ x: 6, y: 6 });
    expect(computeHandlePosition("se", full, vp)).toEqual({ x: 1914, y: 1074 });
  });

  it("keeps size pill clear of action bar near bottom, top, and full-screen edges (VS-09)", () => {
    const overlaps = (
      a: { x: number; y: number; width: number; height: number },
      b: { x: number; y: number; width: number; height: number },
    ) => a.x < b.x + b.width && a.x + a.width > b.x && a.y < b.y + b.height && a.y + a.height > b.y;

    const vp = { width: 2560, height: 1440 };
    // Bottom-right selection: action bar moves above selection, size pill must not hide behind it.
    const bottomRight = { x: 2135, y: 1249, width: 425, height: 191 };
    const barPos = computeBarPosition(bottomRight, 620, 44, vp);
    const barBox = { x: barPos.left, y: barPos.top, width: 620, height: 44 };
    const pillPos = computeSizePillPosition(bottomRight, 92, 24, vp, 60, barBox);
    const pillBox = { x: pillPos.left, y: pillPos.top, width: 92, height: 24 };
    expect(overlaps(pillBox, barBox)).toBe(false);
    expect(pillBox.y).toBeGreaterThanOrEqual(8);
    expect(pillBox.y + pillBox.height).toBeLessThanOrEqual(vp.height - 8);

    // Top-right selection: size pill stays inside viewport and clear of action bar below.
    const topRight = { x: 2135, y: 0, width: 425, height: 150 };
    const barTop = computeBarPosition(topRight, 620, 44, vp);
    const barTopBox = { x: barTop.left, y: barTop.top, width: 620, height: 44 };
    const pillTop = computeSizePillPosition(topRight, 92, 24, vp, 60, barTopBox);
    const pillTopBox = { x: pillTop.left, y: pillTop.top, width: 92, height: 24 };
    expect(overlaps(pillTopBox, barTopBox)).toBe(false);
    expect(pillTopBox.y).toBeGreaterThanOrEqual(8);

    // Full-screen selection: size pill avoids bottom fallback action bar.
    const full = { x: 0, y: 0, width: 2560, height: 1440 };
    const barFull = computeBarPosition(full, 620, 44, vp);
    const barFullBox = { x: barFull.left, y: barFull.top, width: 620, height: 44 };
    const pillFull = computeSizePillPosition(full, 92, 24, vp, 60, barFullBox);
    const pillFullBox = { x: pillFull.left, y: pillFull.top, width: 92, height: 24 };
    expect(overlaps(pillFullBox, barFullBox)).toBe(false);
    expect(pillFullBox.y).toBeGreaterThanOrEqual(8);
  });
});
