import { describe, expect, it } from "vitest";
import { rectFromDrag, toPhysical } from "./coords";

describe("coords", () => {
  it("scales logical to physical pixels", () => {
    expect(toPhysical(100, 50.4, 1.25)).toEqual({ x: 125, y: 63 });
    expect(toPhysical(0, 0, 2)).toEqual({ x: 0, y: 0 });
  });

  it("handles fractional DPI scales without drift", () => {
    // 2880×1620 physical at 150% is 1920×1080 CSS px: the far corner maps exactly.
    expect(toPhysical(1920, 1080, 1.5)).toEqual({ x: 2880, y: 1620 });
    expect(toPhysical(1536, 864, 1.75)).toEqual({ x: 2688, y: 1512 });
  });

  it("normalises drags in any direction", () => {
    expect(rectFromDrag({ x: 30, y: 40 }, { x: 10, y: 5 })).toEqual({
      x: 10,
      y: 5,
      width: 20,
      height: 35,
    });
  });
});
