import type { ThemePreference } from "$contracts";

let mediaCleanup: (() => void) | null = null;

/** White while it is readable on `hex` (WCAG AA, 4.5:1), as WinUI does; otherwise black. */
export function textOnAccent(hex: string): "#000000" | "#ffffff" {
  const clean = hex.replace("#", "");
  if (clean.length !== 6) return "#ffffff";
  const [r = 0, g = 0, b = 0] = [0, 2, 4].map((i) => {
    const v = Number.parseInt(clean.slice(i, i + 2), 16) / 255;
    return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  });
  const luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b;
  return 1.05 / (luminance + 0.05) >= 4.5 ? "#ffffff" : "#000000";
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
    root.style.setProperty("--text-on-accent", textOnAccent(chosenAccent));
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
