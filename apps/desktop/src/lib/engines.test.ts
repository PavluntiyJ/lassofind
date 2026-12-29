import { describe, expect, it } from "vitest";
import type { DrawerState, EngineSpec } from "$contracts";
import { enabledEngines, moveEngineTo, orderEngines, repeatableCapture } from "./engines";

const engines = ["yandex", "bing", "tineye"].map((id) => ({ id }) as EngineSpec);
const ids = (list: EngineSpec[]) => list.map((e) => e.id);

describe("engine lists", () => {
  it("puts the user's order first and ignores unknown ids", () => {
    expect(ids(orderEngines(engines, { engineOrder: ["bing", "gone"] }))).toEqual([
      "bing",
      "yandex",
      "tineye",
    ]);
  });

  it("hides disabled engines", () => {
    const settings = { engineOrder: ["bing"], disabledEngines: ["tineye"] };
    expect(ids(enabledEngines(engines, settings))).toEqual(["bing", "yandex"]);
    expect(
      enabledEngines(engines, { engineOrder: [], disabledEngines: ids(engines) }),
    ).toHaveLength(0);
  });
});

describe("repeatableCapture", () => {
  const state = (captureId: number | null, lastCaptureId: number | null): DrawerState => ({
    tabs: [
      {
        id: "ocr",
        title: "",
        content: {
          type: "text",
          text: "",
          engine: "",
          languages: [],
          autoCopied: false,
          missingLanguages: [],
        },
        status: { state: "ready" },
        url: null,
        captureId,
      },
    ],
    active: "ocr",
    lastCaptureId,
  });

  it("allows only the capture the active tab was made from", () => {
    expect(repeatableCapture(state(1, 1))).toBe(1);
    expect(repeatableCapture(state(1, 2))).toBeNull();
    expect(repeatableCapture(state(1, null))).toBeNull();
    expect(repeatableCapture(state(null, 2))).toBeNull();
  });

  it("uses the kept capture when no tab is open", () => {
    expect(repeatableCapture({ tabs: [], active: null, lastCaptureId: 3 })).toBe(3);
  });
});

describe("moveEngineTo", () => {
  const order = ["google_lens", "yandex", "bing", "saucenao", "tineye"];
  it("uses the final index in both directions without mutating the source", () => {
    const next = moveEngineTo(order, "tineye", 0);
    expect(next).toEqual(["tineye", "google_lens", "yandex", "bing", "saucenao"]);
    expect(moveEngineTo(next, "tineye", 4)).toEqual(order);
    expect(order[0]).toBe("google_lens");
  });

  it("ignores stale or out-of-range moves", () => {
    expect(moveEngineTo(order, "missing", 2)).toBe(order);
    expect(moveEngineTo(order, "bing", -1)).toBe(order);
    expect(moveEngineTo(order, "bing", order.length)).toBe(order);
    expect(moveEngineTo(order, "bing", 2)).toBe(order);
  });
});
