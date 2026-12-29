import { describe, expect, it } from "vitest";
import type { Settings } from "$contracts";
import { cloneSettings, createPersistQueue } from "./settings-queue";

const BASE_SETTINGS: Settings = {
  schemaVersion: 1,
  language: "en",
  hotkey: "Alt+S",
  resultMode: "browser",
  theme: "system",
  drawerWidth: 560,
  engineOrder: ["yandex", "google_lens", "bing"],
  disabledEngines: ["saucenao"],
  translateProvider: "yandex",
  translateTarget: "ru",
  ocrLanguages: ["ru", "en"],
  webviewProfile: "persistent",
  launchAtLogin: false,
  browserOnlyEngines: ["google_lens"],
  copyOcrText: true,
};

describe("cloneSettings", () => {
  it("clones plain objects and Proxy wrappers without DataCloneError", () => {
    const proxied = new Proxy(BASE_SETTINGS, {});
    expect(() => structuredClone(proxied)).toThrow();

    const cloned = cloneSettings(proxied);
    expect(cloned).toEqual(BASE_SETTINGS);

    cloned.theme = "light";
    cloned.engineOrder.push("tineye");
    cloned.disabledEngines.push("bing");
    cloned.ocrLanguages.push("de");
    cloned.browserOnlyEngines.push("yandex");

    expect(BASE_SETTINGS.theme).toBe("system");
    expect(BASE_SETTINGS.engineOrder).toEqual(["yandex", "google_lens", "bing"]);
    expect(BASE_SETTINGS.disabledEngines).toEqual(["saucenao"]);
    expect(BASE_SETTINGS.ocrLanguages).toEqual(["ru", "en"]);
    expect(BASE_SETTINGS.browserOnlyEngines).toEqual(["google_lens"]);
  });
});

describe("createPersistQueue", () => {
  it("does not poison later saves after a synchronous throw or async rejection", async () => {
    const queue = createPersistQueue();
    const errors: string[] = [];
    const executed: string[] = [];

    await queue.enqueue(
      async () => {
        throw new Error("sync-boom");
      },
      (err) => errors.push(String(err)),
    );

    await queue.enqueue(
      () => Promise.reject(new Error("async-boom")),
      (err) => errors.push(String(err)),
    );

    await queue.enqueue(async () => {
      executed.push("saved");
    });

    expect(errors).toHaveLength(2);
    expect(executed).toEqual(["saved"]);
  });

  it("runs concurrent tasks sequentially in FIFO order", async () => {
    const queue = createPersistQueue();
    const trace: string[] = [];

    const p1 = queue.enqueue(async () => {
      trace.push("start-1");
      await new Promise((resolve) => setTimeout(resolve, 15));
      trace.push("end-1");
    });
    const p2 = queue.enqueue(async () => {
      trace.push("start-2");
      trace.push("end-2");
    });

    await Promise.all([p1, p2]);
    expect(trace).toEqual(["start-1", "end-1", "start-2", "end-2"]);
  });
});
