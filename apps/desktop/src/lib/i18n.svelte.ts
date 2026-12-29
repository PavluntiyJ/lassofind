import { listen } from "@tauri-apps/api/event";
import type { Settings, UiLanguage } from "$contracts";
import { api } from "./api";

let language = $state<UiLanguage>("en");

export function setLanguage(next: UiLanguage) {
  language = next;
  if (typeof document !== "undefined") document.documentElement.lang = next;
}

/** Picks the text for the interface language. Both live at the call site. */
export function tr(en: string, ru: string): string {
  return language === "ru" ? ru : en;
}

/** Call before mounting a page, so it never shows the wrong language first. */
export async function initLanguage() {
  await listen<Settings>("settings:changed", (e) => setLanguage(e.payload.language));
  const settings = await api.settings().catch(() => null);
  if (settings) setLanguage(settings.language);
}
