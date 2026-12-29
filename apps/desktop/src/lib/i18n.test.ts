import { afterEach, expect, it } from "vitest";
import { setLanguage, tr } from "./i18n.svelte";

afterEach(() => setLanguage("en"));

it("is English until Russian is chosen", () => {
  expect(tr("Copy", "Копировать")).toBe("Copy");
  setLanguage("ru");
  expect(tr("Copy", "Копировать")).toBe("Копировать");
});
