import { describe, expect, it } from "vitest";
import { textOnAccent } from "./theme";

describe("textOnAccent", () => {
  it("keeps white where it is readable and uses black elsewhere", () => {
    // The default Windows blue: black would score slightly higher, but white is enough.
    expect(textOnAccent("#0078d4")).toBe("#ffffff");
    expect(textOnAccent("#0067c0")).toBe("#ffffff");
    expect(textOnAccent("#005fb8")).toBe("#ffffff");
    expect(textOnAccent("#60cdff")).toBe("#000000");
    // Teal looks dark but white on it has a contrast of only 2.5.
    expect(textOnAccent("#00b7c3")).toBe("#000000");
  });
});
