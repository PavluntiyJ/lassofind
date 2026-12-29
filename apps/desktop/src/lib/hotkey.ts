import { tr } from "./i18n.svelte";

export interface KeyLikeEvent {
  code: string;
  key: string;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  metaKey: boolean;
}

export type HotkeyParseResult =
  | { kind: "modifier-only"; preview: string }
  | { kind: "ok"; combo: string }
  | { kind: "invalid"; reason: string };

const MODIFIER_CODES = new Set([
  "ControlLeft",
  "ControlRight",
  "AltLeft",
  "AltRight",
  "ShiftLeft",
  "ShiftRight",
  "MetaLeft",
  "MetaRight",
]);

const NAMED_CODES: Record<string, string> = {
  Space: "Space",
  PrintScreen: "PrintScreen",
  Insert: "Insert",
  Delete: "Delete",
  Home: "Home",
  End: "End",
  PageUp: "PageUp",
  PageDown: "PageDown",
  Pause: "Pause",
};

const RU_TO_LATIN: Record<string, string> = {
  й: "Q",
  ц: "W",
  у: "E",
  к: "R",
  е: "T",
  н: "Y",
  г: "U",
  ш: "I",
  щ: "O",
  з: "P",
  ф: "A",
  ы: "S",
  в: "D",
  а: "F",
  п: "G",
  р: "H",
  о: "J",
  л: "K",
  д: "L",
  я: "Z",
  ч: "X",
  с: "C",
  м: "V",
  и: "B",
  т: "N",
  ь: "M",
};

const KEY_TO_CODE: Record<string, string> = {
  Control: "ControlLeft",
  Alt: "AltLeft",
  AltGraph: "AltLeft",
  Shift: "ShiftLeft",
  Meta: "MetaLeft",
  OS: "MetaLeft",
  Escape: "Escape",
  Esc: "Escape",
  Enter: "Enter",
  ArrowLeft: "ArrowLeft",
  Left: "ArrowLeft",
  ArrowRight: "ArrowRight",
  Right: "ArrowRight",
  ArrowUp: "ArrowUp",
  Up: "ArrowUp",
  ArrowDown: "ArrowDown",
  Down: "ArrowDown",
  " ": "Space",
  Spacebar: "Space",
  Space: "Space",
  PrintScreen: "PrintScreen",
  Insert: "Insert",
  Delete: "Delete",
  Del: "Delete",
  Home: "Home",
  End: "End",
  PageUp: "PageUp",
  PageDown: "PageDown",
  Pause: "Pause",
};

function isKnownCode(code: string): boolean {
  if (MODIFIER_CODES.has(code) || code in NAMED_CODES) {
    return true;
  }
  if (
    code === "Escape" ||
    code === "Enter" ||
    code === "NumpadEnter" ||
    code === "ArrowLeft" ||
    code === "ArrowRight" ||
    code === "ArrowUp" ||
    code === "ArrowDown"
  ) {
    return true;
  }
  return (
    /^Key[A-Z]$/.test(code) ||
    /^Digit[0-9]$/.test(code) ||
    /^Numpad[0-9]$/.test(code) ||
    /^F([1-9]|1[0-9]|2[0-4])$/.test(code)
  );
}

/**
 * Returns the physical `e.code` when present and recognized, falling back to
 * `e.key` (including Russian ЙЦУКЕН → Latin mapping) for synthetic / RDP input.
 */
export function resolveKeyCode(e: { code: string; key?: string }): string {
  if (e.code && isKnownCode(e.code)) {
    return e.code;
  }
  const rawKey = e.key ?? "";
  if (!rawKey) {
    return e.code;
  }
  const named = KEY_TO_CODE[rawKey];
  if (named) {
    return named;
  }
  if (/^F([1-9]|1[0-9]|2[0-4])$/i.test(rawKey)) {
    return rawKey.toUpperCase();
  }
  if (/^[a-zA-Z]$/.test(rawKey)) {
    return `Key${rawKey.toUpperCase()}`;
  }
  if (/^[0-9]$/.test(rawKey)) {
    return `Digit${rawKey}`;
  }
  const ruLatin = RU_TO_LATIN[rawKey.toLowerCase()];
  if (ruLatin) {
    return `Key${ruLatin}`;
  }
  return e.code;
}

export function isEscapeKey(e: { code: string; key?: string }): boolean {
  return resolveKeyCode(e) === "Escape";
}

export function codeToAcceleratorKey(code: string): string | null {
  if (/^Key[A-Z]$/.test(code)) {
    return code.slice(3);
  }
  if (/^Digit[0-9]$/.test(code)) {
    return code.slice(5);
  }
  if (/^Numpad[0-9]$/.test(code)) {
    return code.slice(6);
  }
  if (/^F([1-9]|1[0-9]|2[0-4])$/.test(code)) {
    return code;
  }
  return NAMED_CODES[code] ?? null;
}

export function formatLiveModifiers(e: KeyLikeEvent): string {
  const parts: string[] = [];
  if (e.ctrlKey) parts.push("Ctrl");
  if (e.altKey) parts.push("Alt");
  if (e.shiftKey) parts.push("Shift");
  if (e.metaKey) parts.push("Super");
  return parts.length > 0 ? `${parts.join(" + ")} + …` : tr("Press the keys…", "Нажмите клавиши…");
}

export function formatHotkeyEvent(e: KeyLikeEvent): HotkeyParseResult {
  const code = resolveKeyCode(e);
  if (MODIFIER_CODES.has(code)) {
    return { kind: "modifier-only", preview: formatLiveModifiers(e) };
  }

  const key = codeToAcceleratorKey(code);
  if (!key) {
    return {
      kind: "invalid",
      reason: tr(
        "Use letters, digits, F1–F24, Space, PrintScreen or navigation keys",
        "Используйте буквы, цифры, F1–F24, Space, PrintScreen или навигационные клавиши",
      ),
    };
  }

  const isFunction = /^F\d+$/.test(key);
  const isPrint = key === "PrintScreen";
  if (!e.ctrlKey && !e.altKey && !e.metaKey && !isFunction && !isPrint) {
    return {
      kind: "invalid",
      reason: tr(
        "Add Ctrl, Alt or Win, or the key will get in the way of typing",
        "Добавьте Ctrl, Alt или Win (иначе клавиша будет мешать вводу текста)",
      ),
    };
  }

  const parts: string[] = [];
  if (e.ctrlKey) parts.push("Ctrl");
  if (e.altKey) parts.push("Alt");
  if (e.shiftKey) parts.push("Shift");
  if (e.metaKey) parts.push("Super");
  parts.push(key);
  return { kind: "ok", combo: parts.join("+") };
}
