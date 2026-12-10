import { describe, expect, it } from "vitest";
import i18n from "./i18n";

describe("documents locale namespace", () => {
  it("has English and French, and other languages fall back to English", () => {
    const key = "documents:open_link_title";
    expect(i18n.t(key, { lng: "en" })).toBe("Open this link?");
    expect(i18n.t(key, { lng: "fr" })).toBe("Ouvrir ce lien ?");
    expect(i18n.t(key, { lng: "ja" })).toBe("Open this link?");
    expect(i18n.t("documents:count", { lng: "en", count: 1 })).toBe("1 document");
    expect(i18n.t("documents:count", { lng: "fr", count: 2 })).toBe("2 documents");
  });
});
