import type { ThemePreference } from "$contracts";

let mediaCleanup: (() => void) | null = null;

function isLightHex(hex: string): boolean {
  const clean = hex.replace("#", "");
  if (clean.length !== 6) return false;
  const r = Number.parseInt(clean.slice(0, 2), 16);
  const g = Number.parseInt(clean.slice(2, 4), 16);
  const b = Number.parseInt(clean.slice(4, 6), 16);
  // Relative sRGB luminance check for crisp black/white foreground on accent buttons.
  const luminance = (0.299 * r + 0.587 * g + 0.114 * b) / 255;
  return luminance > 0.62;
}

export function resolveThemeMode(pref: ThemePreference): "dark" | "light" {
  if (pref === "dark" || pref === "light") return pref;
  if (typeof window !== "undefined" && typeof window.matchMedia === "function") {
    return window.matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
  }
  return "dark";
}

export interface ThemeOptions {
  accentHex?: string | null;
  accentLightHex?: string | null;
  supportsMica?: boolean;
}

export function applyTheme(pref: ThemePreference, options: ThemeOptions = {}): "dark" | "light" {
  if (mediaCleanup) {
    mediaCleanup();
    mediaCleanup = null;
  }

  const updateDom = () => {
    const mode = resolveThemeMode(pref);
    const root = document.documentElement;
    root.dataset.theme = mode;
    root.dataset.material = options.supportsMica ? "mica" : "solid";
    root.style.colorScheme = mode;

    const chosenAccent =
      mode === "dark" ? (options.accentLightHex ?? "#60cdff") : (options.accentHex ?? "#005fb8");
    root.style.setProperty("--accent", chosenAccent);
    root.style.setProperty("--text-on-accent", isLightHex(chosenAccent) ? "#000000" : "#ffffff");
    return mode;
  };

  const resolved = updateDom();
  if (
    pref === "system" &&
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function"
  ) {
    const mq = window.matchMedia("(prefers-color-scheme: light)");
    const listener = () => {
      updateDom();
    };
    mq.addEventListener("change", listener);
    mediaCleanup = () => mq.removeEventListener("change", listener);
  }
  return resolved;
}
