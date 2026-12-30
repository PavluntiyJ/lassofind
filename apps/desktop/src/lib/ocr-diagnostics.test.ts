import { describe, expect, it } from "vitest";
import {
  analyzeOcrLanguages,
  isTagInstalled,
  parseLanguageList,
  primarySubtag,
  tesseractInstallCommands,
} from "./ocr-diagnostics";

describe("ocr language diagnostics", () => {
  it("parses and deduplicates BCP-47 tags", () => {
    expect(parseLanguageList("ru, en-US; RU  ja")).toEqual(["ru", "en-US", "ja"]);
    expect(primarySubtag("ru-RU")).toBe("ru");
  });

  it("matches primary subtags against regional installed packs", () => {
    expect(isTagInstalled("en", ["en-US", "de-DE"])).toBe(true);
    expect(isTagInstalled("ru", ["en-US"])).toBe(false);
  });

  it("flags missing ru-RU when Russian is requested but not installed", () => {
    const diag = analyzeOcrLanguages(["ru", "en"], ["en-US"]);
    expect(diag.matched).toEqual(["en"]);
    expect(diag.missing).toEqual(["ru"]);
    expect(diag.russianMissing).toBe(true);

    const ok = analyzeOcrLanguages(["ru", "en"], ["en-US", "ru-RU"]);
    expect(ok.missing).toEqual([]);
    expect(ok.russianMissing).toBe(false);
  });
});

describe("Tesseract install commands", () => {
  it("installs Tesseract and the missing languages", () => {
    expect(tesseractInstallCommands(["ru", "en-US"], false).map((c) => c.command)).toEqual([
      "sudo apt install tesseract-ocr tesseract-ocr-rus tesseract-ocr-eng",
      "sudo dnf install tesseract tesseract-langpack-rus tesseract-langpack-eng",
      "sudo pacman -S tesseract tesseract-data-rus tesseract-data-eng",
    ]);
  });

  it("installs only languages when Tesseract is there", () => {
    expect(tesseractInstallCommands(["zh"], true).map((c) => c.command)).toEqual([
      "sudo apt install tesseract-ocr-chi-sim",
      "sudo dnf install tesseract-langpack-chi_sim",
      "sudo pacman -S tesseract-data-chi_sim",
    ]);
  });

  it("never puts an unknown tag into a command", () => {
    expect(tesseractInstallCommands(["xx", "$(reboot)"], true)).toEqual([]);
    expect(tesseractInstallCommands(["ces"], true)[0]?.command).toBe(
      "sudo apt install tesseract-ocr-ces",
    );
  });
});
