import type { Settings } from "$contracts";

/**
 * Produces a plain deep copy of `Settings` without relying on `structuredClone`,
 * which throws `DataCloneError` when passed a Svelte 5 `$state` Proxy.
 */
export function cloneSettings(source: Settings): Settings {
  return {
    schemaVersion: source.schemaVersion,
    language: source.language,
    hotkey: source.hotkey,
    resultMode: source.resultMode,
    theme: source.theme,
    drawerWidth: source.drawerWidth,
    engineOrder: [...source.engineOrder],
    disabledEngines: [...source.disabledEngines],
    translateProvider: source.translateProvider,
    translateTarget: source.translateTarget,
    ocrLanguages: [...source.ocrLanguages],
    webviewProfile: source.webviewProfile,
    launchAtLogin: source.launchAtLogin,
    browserOnlyEngines: [...source.browserOnlyEngines],
    copyOcrText: source.copyOcrText,
  };
}

export interface PersistQueue {
  enqueue(task: () => Promise<void>, onError?: (err: unknown) => void): Promise<void>;
}

/**
 * Serializes settings persistence tasks while isolating failures so one failed
 * save never leaves the queue permanently rejected.
 */
export function createPersistQueue(): PersistQueue {
  let tail: Promise<void> = Promise.resolve();

  return {
    enqueue(task: () => Promise<void>, onError?: (err: unknown) => void): Promise<void> {
      const next = tail.then(async () => {
        try {
          await task();
        } catch (err) {
          onError?.(err);
        }
      });
      tail = next;
      return next;
    },
  };
}
