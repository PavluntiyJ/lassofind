import { describe, expect, it } from "vitest";
import { rectFromDrag, toPhysical } from "./coords";

describe("coords", () => {
  it("scales logical to physical pixels", () => {
    expect(toPhysical(100, 50.4, 1.25)).toEqual({ x: 125, y: 63 });
    expect(toPhysical(0, 0, 2)).toEqual({ x: 0, y: 0 });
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
