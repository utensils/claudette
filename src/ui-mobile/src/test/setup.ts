import "@testing-library/jest-dom/vitest";
import { afterEach, beforeEach } from "vitest";
import { cleanup } from "@testing-library/react";
import i18n from "../i18n";

// A key missing from the English bundle fails the test that rendered it.
// English is the source and the fallback, so "missing" means missing there.
const missing: string[] = [];

beforeEach(async () => {
  missing.length = 0;
  await i18n.changeLanguage("en");
  i18n.options.saveMissing = true;
  i18n.options.missingKeyHandler = (_langs, ns, key) => {
    missing.push(`${ns}:${key}`);
  };
});

afterEach(() => {
  cleanup();
  document.body.removeAttribute("style");
  if (missing.length > 0) {
    throw new Error(`Missing English i18n keys: ${[...new Set(missing)].join(", ")}`);
  }
});
