import { describe, expect, it } from "vitest";
import {
  analyzeOcrLanguages,
  isTagInstalled,
  parseLanguageList,
  primarySubtag,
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
