import { describe, expect, it } from "vitest";
import { formatHotkeyEvent, formatLiveModifiers } from "./hotkey";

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
    ).toBe("Нажмите сочетание…");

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
});
