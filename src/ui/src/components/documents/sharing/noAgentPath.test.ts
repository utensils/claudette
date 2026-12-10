import { describe, expect, it } from "vitest";
import enDocuments from "../../../locales/en/documents.json";
import frDocuments from "../../../locales/fr/documents.json";

// Every source file of the sharing feature, tests excluded.
const sources = import.meta.glob<string>(["./*.ts", "./*.tsx", "!./*.test.ts", "!./*.test.tsx"], {
  query: "?raw",
  import: "default",
  eager: true,
});

describe("sharing and received documents", () => {
  it("embed only through DocumentFrame and never reach an agent", () => {
    expect(Object.keys(sources).length).toBeGreaterThan(5);
    for (const [file, text] of Object.entries(sources)) {
      for (const banned of [
        /<iframe/i,
        /srcdoc/i,
        /dangerouslySetInnerHTML/,
        /innerHTML/,
        /createObjectURL/,
        // No selection or agent hook-up for a received document (D82).
        /onSelection/,
        /renderSelectionActions/,
        /openDocumentPane/,
        /openDocumentInLibrary/,
        /composerDocRef/i,
        // Secrets are never logged (D83).
        /console\./,
      ]) {
        expect(banned.test(text), `${file} matches ${banned}`).toBe(false);
      }
    }
  });

  it("never says publish in the new strings (D79)", () => {
    const text = JSON.stringify([
      enDocuments.share,
      enDocuments.pages,
      enDocuments.received,
      frDocuments.share,
      frDocuments.pages,
      frDocuments.received,
    ]);
    expect(text).not.toMatch(/publish/i);
    // French: publier, publié, publication (but "publique" is fine).
    expect(text).not.toMatch(/publi(er|é|e\b|cation|ons|ez)/i);
  });
});
