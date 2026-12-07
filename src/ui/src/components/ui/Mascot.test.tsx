// @vitest-environment happy-dom

import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { Mascot, MASCOT_POSES } from "./Mascot";
import { cleanupUi, renderUi } from "./test-render";

afterEach(async () => {
  await cleanupUi();
});

const __dirname = dirname(fileURLToPath(import.meta.url));

const UI_DIR = resolve(__dirname, "mascot");
const REPO_ASSETS = resolve(__dirname, "../../../../../assets/mascot");

describe("Mascot", () => {
  it("is decorative by default", async () => {
    const { container } = await renderUi(<Mascot pose="idle" />);
    const img = container.querySelector("img")!;
    expect(img.getAttribute("alt")).toBe("");
    expect(img.getAttribute("aria-hidden")).toBe("true");
  });

  it("is named when given a label", async () => {
    const { container } = await renderUi(
      <Mascot pose="needs-you" label="An agent needs you" />,
    );
    const named = container.querySelector("img")!;
    expect(named.getAttribute("alt")).toBe("An agent needs you");
    expect(named.hasAttribute("aria-hidden")).toBe(false);
    expect(named.dataset.pose).toBe("needs-you");
  });

  it("keeps the artwork's 1024:820 aspect at every size", async () => {
    const { container } = await renderUi(<Mascot pose="done" size={96} />);
    const img = container.querySelector("img")!;
    expect(img.getAttribute("width")).toBe("96");
    expect(img.getAttribute("height")).toBe("77");
  });

  it.each(MASCOT_POSES)("%s ships the design system's SVG, with a reduced-motion rule", (pose) => {
    const bundled = readFileSync(resolve(UI_DIR, `mascot-${pose}.svg`), "utf8");
    // The copy under assets/mascot is the canonical source the docs and
    // packaging use; the webview bundles its own copy. Keep them identical.
    expect(bundled).toBe(readFileSync(resolve(REPO_ASSETS, `mascot-${pose}.svg`), "utf8"));
    expect(bundled).toContain("prefers-reduced-motion:reduce");
    expect(bundled).not.toMatch(/<script|\son[a-z]+=/i);
  });
});
