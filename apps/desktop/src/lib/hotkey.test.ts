import { describe, expect, it } from "vitest";
import { formatHotkeyEvent, formatLiveModifiers, isEscapeKey } from "./hotkey";

describe("hotkey formatter", () => {
  it("maps physical e.code even when Russian keyboard layout is active", () => {
    const res = formatHotkeyEvent({
      code: "KeyS",
      key: "ы",
      ctrlKey: false,
      altKey: true,
      shiftKey: false,
      metaKey: false,
    });
    expect(res).toEqual({ kind: "ok", combo: "Alt+S" });
  });

  it("formats combined modifiers and function or PrintScreen keys", () => {
    expect(
      formatHotkeyEvent({
        code: "KeyF",
        key: "А",
        ctrlKey: true,
        altKey: false,
        shiftKey: true,
        metaKey: false,
      }),
    ).toEqual({ kind: "ok", combo: "Ctrl+Shift+F" });

    expect(
      formatHotkeyEvent({
        code: "PrintScreen",
        key: "PrintScreen",
        ctrlKey: false,
        altKey: false,
        shiftKey: false,
        metaKey: false,
      }),
    ).toEqual({ kind: "ok", combo: "PrintScreen" });

    expect(
      formatHotkeyEvent({
        code: "F9",
        key: "F9",
        ctrlKey: false,
        altKey: false,
        shiftKey: false,
        metaKey: false,
      }),
    ).toEqual({ kind: "ok", combo: "F9" });
  });

  it("rejects bare keys and Shift-only combos while previewing modifiers", () => {
    const mod = formatHotkeyEvent({
      code: "ControlLeft",
      key: "Control",
      ctrlKey: true,
      altKey: false,
      shiftKey: true,
      metaKey: false,
    });
    expect(mod).toEqual({ kind: "modifier-only", preview: "Ctrl + Shift + …" });
    expect(
      formatLiveModifiers({
        code: "",
        key: "",
        ctrlKey: false,
        altKey: false,
        shiftKey: false,
        metaKey: false,
      }),
    ).toBe("Нажмите клавиши…");

    const shiftOnly = formatHotkeyEvent({
      code: "KeyS",
      key: "S",
      ctrlKey: false,
      altKey: false,
      shiftKey: true,
      metaKey: false,
    });
    expect(shiftOnly.kind).toBe("invalid");
  });

  it("falls back to e.key for synthetic events without e.code in EN and RU layouts", () => {
    expect(
      formatHotkeyEvent({
        code: "",
        key: "s",
        ctrlKey: false,
        altKey: true,
        shiftKey: false,
        metaKey: false,
      }),
    ).toEqual({ kind: "ok", combo: "Alt+S" });

    expect(
      formatHotkeyEvent({
        code: "",
        key: "ы",
        ctrlKey: false,
        altKey: true,
        shiftKey: false,
        metaKey: false,
      }),
    ).toEqual({ kind: "ok", combo: "Alt+S" });

    expect(
      formatHotkeyEvent({
        code: "",
        key: "А",
        ctrlKey: true,
        altKey: false,
        shiftKey: true,
        metaKey: false,
      }),
    ).toEqual({ kind: "ok", combo: "Ctrl+Shift+F" });

    expect(
      formatHotkeyEvent({
        code: "",
        key: "Control",
        ctrlKey: true,
        altKey: false,
        shiftKey: false,
        metaKey: false,
      }),
    ).toEqual({ kind: "modifier-only", preview: "Ctrl + …" });

    expect(
      formatHotkeyEvent({
        code: "",
        key: "F9",
        ctrlKey: false,
        altKey: false,
        shiftKey: false,
        metaKey: false,
      }),
    ).toEqual({ kind: "ok", combo: "F9" });

    expect(
      formatHotkeyEvent({
        code: "",
        key: "PrintScreen",
        ctrlKey: false,
        altKey: false,
        shiftKey: false,
        metaKey: false,
      }),
    ).toEqual({ kind: "ok", combo: "PrintScreen" });

    expect(
      formatHotkeyEvent({
        code: "",
        key: " ",
        ctrlKey: true,
        altKey: false,
        shiftKey: false,
        metaKey: false,
      }),
    ).toEqual({ kind: "ok", combo: "Ctrl+Space" });

    expect(isEscapeKey({ code: "", key: "Escape" })).toBe(true);
    expect(isEscapeKey({ code: "Escape", key: "Escape" })).toBe(true);
    expect(isEscapeKey({ code: "", key: "s" })).toBe(false);
  });
});
