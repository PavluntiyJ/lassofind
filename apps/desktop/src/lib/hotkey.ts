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
  return parts.length > 0 ? `${parts.join(" + ")} + …` : "Нажмите сочетание…";
}

export function formatHotkeyEvent(e: KeyLikeEvent): HotkeyParseResult {
  if (MODIFIER_CODES.has(e.code)) {
    return { kind: "modifier-only", preview: formatLiveModifiers(e) };
  }

  const key = codeToAcceleratorKey(e.code);
  if (!key) {
    return {
      kind: "invalid",
      reason: "Используйте буквы, цифры, F1–F24, Space, PrintScreen или навигационные клавиши",
    };
  }

  const isFunction = /^F\d+$/.test(key);
  const isPrint = key === "PrintScreen";
  if (!e.ctrlKey && !e.altKey && !e.metaKey && !isFunction && !isPrint) {
    return {
      kind: "invalid",
      reason: "Добавьте Ctrl, Alt или Win (иначе клавиша будет мешать вводу текста)",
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
