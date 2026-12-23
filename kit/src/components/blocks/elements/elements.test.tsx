// @vitest-environment happy-dom

import { readFileSync } from "node:fs";
import { join } from "node:path";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { beforeAll, describe, expect, it, vi } from "vitest";
import { BLOCK_TAGS, defineBlockElements, parseDocumentBlock, readBlockSource } from "./defineBlockElements";
import { createDocumentBlockHost } from "./documentHost";
import { asResources, readInjectedResources, RESOURCES_ATTR } from "./documentResources";
import { coralFromAppTheme, shadowStylesheet, themeDefaults, TOKEN_MAP, type KitTheme } from "./shadowStyles";
import { kitStrings, makeTranslate } from "./translate";
import { RICH_BLOCK_KINDS } from "../types";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const UI_SRC = join(__dirname, "../../..");
const REPO = join(UI_SRC, "../..");
const read = (path: string) => readFileSync(path, "utf8");
const DOC_THEME = read(join(REPO, "src/documents/guide/theme.css"));
const APP_THEME = read(join(REPO, "assets/ui/theme.css"));
const STRINGS = kitStrings(JSON.parse(read(join(REPO, "assets/ui/locales/en/chat.json"))) as Record<string, unknown>);
const THEME: KitTheme = { documentTheme: DOC_THEME, coral: coralFromAppTheme(APP_THEME) };
const RESOURCES_FIXTURE = read(join(REPO, "src/tests/fixtures/documents/block-resources.json"));
const t = makeTranslate(STRINGS);

/** Let React and mutation observers run. */
const settle = () =>
  act(async () => {
    await new Promise((r) => setTimeout(r, 0));
    await new Promise((r) => setTimeout(r, 0));
  });

async function place(html: string): Promise<HTMLElement> {
  const host = document.createElement("div");
  await act(async () => {
    host.innerHTML = html;
    document.body.appendChild(host);
  });
  await settle();
  return host;
}

const shadow = (el: Element | null) => {
  if (!el?.shadowRoot) throw new Error("no shadow root");
  return el.shadowRoot;
};

// Tags already in the page when the kit loads (upgrade) are checked in
// WebKit by `probes/blocks-after.html`: happy-dom 20.9 does not upgrade
// elements that existed before `define`.
beforeAll(async () => {
  await act(async () => {
    defineBlockElements(window.customElements, { css: ".probe{}", theme: THEME, strings: STRINGS });
  });
  await settle();
});

describe("cd-* elements", () => {
  it("defines the eleven tags, one per kind, once", () => {
    expect(BLOCK_TAGS.map(([, kind]) => kind)).toEqual([...RICH_BLOCK_KINDS]);
    expect(BLOCK_TAGS.map(([tag]) => tag)).toEqual([
      "cd-metrics",
      "cd-chart",
      "cd-table",
      "cd-status",
      "cd-callout",
      "cd-choice",
      "cd-decision",
      "cd-plan",
      "cd-compare",
      "cd-annotate",
      "cd-code",
    ]);
    for (const [tag] of BLOCK_TAGS) expect(window.customElements.get(tag), tag).toBeDefined();
    const before = window.customElements.get("cd-chart");
    defineBlockElements(window.customElements, { css: "", theme: THEME, strings: STRINGS });
    expect(window.customElements.get("cd-chart")).toBe(before);
  });

  it("draws a callout from attributes and text, inside its shadow root only", async () => {
    const host = await place('<cd-callout kind="ask" by="Friday">Approve the plan</cd-callout>');
    const el = host.querySelector("cd-callout")!;
    const root = shadow(el);
    expect(root.querySelector('[data-callout="ask"]')).not.toBeNull();
    expect(root.textContent).toContain("Ask");
    expect(root.textContent).toContain("Approve the plan");
    // The light DOM is untouched: no kit markup or styles leak onto the page.
    expect(el.innerHTML).toBe("Approve the plan");
    expect(document.head.querySelector("style")).toBeNull();
  });

  it("redraws when the text or an attribute changes", async () => {
    const host = await place('<cd-callout kind="note">first</cd-callout>');
    const el = host.querySelector("cd-callout")!;
    await act(async () => {
      el.textContent = "second";
    });
    await settle();
    expect(shadow(el).textContent).toContain("second");
    await act(async () => el.setAttribute("kind", "risk"));
    await settle();
    expect(shadow(el).querySelector('[data-callout="risk"]')).not.toBeNull();
  });

  it("reads JSON from a data attribute", async () => {
    const data = JSON.stringify({ decided: "Ship Friday", because: "QA signed off" });
    const host = await place(`<cd-decision data='${data}'></cd-decision>`);
    expect(shadow(host.querySelector("cd-decision")).textContent).toContain("Ship Friday");
  });

  it("reads JSON from src=#id, with the script after the tag", async () => {
    const host = await place(
      `<cd-status src="#s1"></cd-status>
       <script type="application/json" id="s1">[{"name":"build","state":"done"}]</script>`,
    );
    expect(shadow(host.querySelector("cd-status")).textContent).toContain("build");
  });

  it("fills a block whose JSON script is added later", async () => {
    const host = await place('<cd-metrics src="#later"></cd-metrics>');
    const el = host.querySelector("cd-metrics")!;
    expect(shadow(el).querySelector('[role="alert"]')?.textContent).toContain('id="later"');
    await act(async () => {
      const s = document.createElement("script");
      s.type = "application/json";
      s.id = "later";
      s.textContent = '[{"label":"p50","value":"120 ms"}]';
      host.appendChild(s);
    });
    await settle();
    expect(shadow(el).querySelector('[role="alert"]')).toBeNull();
    expect(shadow(el).textContent).toContain("120 ms");
  });

  it("redraws when its JSON script is edited after the first draw", async () => {
    const host = await place(
      `<cd-status src="#s2"></cd-status>
       <script type="application/json" id="s2">[{"name":"build","state":"done"}]</script>`,
    );
    const el = host.querySelector("cd-status")!;
    expect(shadow(el).textContent).toContain("build");
    await act(async () => {
      host.querySelector("#s2")!.textContent = '[{"name":"deploy","state":"done"}]';
    });
    await settle();
    expect(shadow(el).textContent).toContain("deploy");
    expect(shadow(el).textContent).not.toContain("build");
  });

  it("does not redraw a block waiting on a missing id for unrelated page changes", async () => {
    const host = await place('<cd-chart src="#never"></cd-chart>');
    expect(shadow(host.querySelector("cd-chart")).querySelector('[role="alert"]')?.textContent).toContain('id="never"');
    const proto = Object.getPrototypeOf(createRoot(document.createElement("div"))) as { render: () => void };
    const render = vi.spyOn(proto, "render");
    try {
      await act(async () => {
        for (let i = 0; i < 5; i++) host.appendChild(document.createElement("p")).id = `other-${i}`;
      });
      await settle();
      expect(render).not.toHaveBeenCalled();
    } finally {
      render.mockRestore();
    }
  });

  it("draws tags added after load", async () => {
    const host = await place("");
    await act(async () => {
      const el = document.createElement("cd-callout");
      el.setAttribute("kind", "caveat");
      el.textContent = "Late";
      host.appendChild(el);
    });
    await settle();
    expect(shadow(host.querySelector("cd-callout")).textContent).toContain("Late");
  });

  it("draws a validation error in place, naming the field, with the source", async () => {
    const bad = JSON.stringify({ kind: "shout", text: "x" });
    const host = await place(`<cd-callout data='${bad}'></cd-callout>`);
    const root = shadow(host.querySelector("cd-callout"));
    expect(root.querySelector('[data-rich-block-state="error"]')).not.toBeNull();
    expect(root.querySelector('[role="alert"]')?.textContent).toMatch(/kind/);
    expect(root.querySelector("pre[data-cd-source]")?.textContent).toBe(bad);
  });

  it("draws an error for a tag with no data and for JSON that does not parse", async () => {
    const host = await place('<cd-chart></cd-chart><cd-plan data="{nope"></cd-plan>');
    expect(shadow(host.querySelector("cd-chart")).querySelector('[role="alert"]')?.textContent).toContain(
      "<cd-chart> needs its JSON",
    );
    expect(shadow(host.querySelector("cd-plan")).querySelector('[role="alert"]')?.textContent).toContain(
      "Not valid JSON",
    );
  });

  it("draws file-backed blocks as not available when the document has no resources", async () => {
    const code = JSON.stringify({ path: "src/lib.rs", lines: [1, 3] });
    const table = JSON.stringify({ columns: [{ key: "day" }], source: "data/x.csv" });
    const host = await place(`<cd-code data='${code}'></cd-code><cd-table data='${table}'></cd-table>`);
    await settle();
    expect(shadow(host.querySelector("cd-code")).querySelector('[role="alert"]')?.textContent).toBe(
      "src/lib.rs is not available in this document",
    );
    expect(shadow(host.querySelector("cd-table")).textContent).toContain(
      "data/x.csv is not available in this document",
    );
  });

  it("hides Choose, Open in editor and copy, which a document does not offer", async () => {
    const choice = JSON.stringify({
      caption: "Queue",
      criteria: ["Cost"],
      options: [
        { id: "A", name: "SQS", cells: ["Low"], recommended: true },
        { id: "B", name: "Kafka", cells: ["High"] },
      ],
    });
    const host = await place(`<cd-choice data='${choice}'></cd-choice>`);
    const root = shadow(host.querySelector("cd-choice"));
    expect(root.textContent).toContain("SQS");
    expect(root.querySelector("[data-choose]")).toBeNull();
    expect(root.querySelector('[aria-label*="Copy"]')).toBeNull();
  });
});

describe("reading a tag's JSON", () => {
  const el = (html: string) => {
    const div = document.createElement("div");
    div.innerHTML = html;
    return div.firstElementChild!;
  };

  it("waits while the document is still parsing instead of drawing an error", () => {
    expect(readBlockSource(el('<cd-chart src="#missing"></cd-chart>'), "chart", false, t)).toEqual({ state: "pending" });
    expect(readBlockSource(el("<cd-chart></cd-chart>"), "chart", false, t)).toEqual({ state: "pending" });
    expect(readBlockSource(el('<cd-callout kind="ask"></cd-callout>'), "callout", false, t)).toEqual({
      state: "pending",
    });
  });

  it("refuses a src that is not #id or names something other than a JSON script", () => {
    expect(readBlockSource(el('<cd-chart src="data.json"></cd-chart>'), "chart", true, t).state).toBe("error");
    const div = document.createElement("div");
    div.innerHTML = '<cd-chart src="#x"></cd-chart><p id="x">{}</p>';
    document.body.appendChild(div);
    const r = readBlockSource(div.firstElementChild!, "chart", true, t);
    div.remove();
    expect(r.state).toBe("error");
  });

  it("treats a code or plan body that is not a block as an error, unlike chat", () => {
    const code = parseDocumentBlock("code", JSON.stringify({ lines: [1, 2] }));
    expect(code.ok).toBe(false);
    expect(!code.ok && code.notABlock).toBeFalsy();
    expect(!code.ok && code.field).toBe("path");
    const plan = parseDocumentBlock("plan", "[]");
    expect(plan.ok).toBe(false);
  });
});

describe("the document host", () => {
  const resources = asResources(JSON.parse(RESOURCES_FIXTURE));

  it("parses the resources fixture shared with Rust", () => {
    expect(resources).not.toBeNull();
    expect(asResources({ files: {} })).toBeNull();
  });

  it("reads files, images and pinned excerpts from the resources, and nothing else", async () => {
    const host = createDocumentBlockHost({ t, resources: async () => resources });
    expect((await host.readTextFile("data/latency.csv")).content).toContain("Mon,120");
    expect(await host.readImage("shots/before.png")).toMatch(/^data:image\/png;base64,/);
    const x = await host.readCodeExcerpt({ path: "src/lib.rs", commit: "abc1234", from: 3, to: 4 });
    expect(x.lines.map((l) => l.text)).toEqual(["fn main() {", "}"]);
    expect(x.head_commit).toBe("");
    const d = await host.readCodeExcerpt({ path: "src/lib.rs", from: 1, to: 2, diffFrom: "0123456" });
    expect(d.diff?.lines).toHaveLength(2);
    await expect(host.readTextFile("other.csv")).rejects.toThrow("other.csv is not available in this document");
    await expect(host.readCodeExcerpt({ path: "src/lib.rs", from: 3, to: 4 })).rejects.toThrow(
      "not available in this document",
    );
    expect(host.choose).toBeUndefined();
    expect(host.openFile).toBeUndefined();
    expect(host.copyText).toBeUndefined();
  });

  it("says nothing about HEAD for a pinned excerpt", async () => {
    const { BlockView } = await import("../BlockView");
    const { BlockHostProvider } = await import("../host");
    const { createRoot } = await import("react-dom/client");
    const parsed = parseDocumentBlock("code", JSON.stringify({ path: "src/lib.rs", commit: "abc1234", lines: [3, 4] }));
    if (!parsed.ok) throw new Error(parsed.error);
    const div = document.createElement("div");
    document.body.appendChild(div);
    const root = createRoot(div);
    const host = createDocumentBlockHost({ t, resources: async () => resources });
    await act(async () => {
      root.render(
        <BlockHostProvider host={host}>
          <BlockView spec={parsed.spec} fallback={null} />
        </BlockHostProvider>,
      );
    });
    await settle();
    expect(div.textContent).toContain("fn main() {");
    expect(div.textContent).toContain("Pinned to abc1234");
    expect(div.textContent).not.toMatch(/HEAD/);
    await act(async () => root.unmount());
  });

  it("takes the last injected resources element", () => {
    const doc = document.implementation.createHTMLDocument("x");
    doc.body.innerHTML = `<script type="application/json" ${RESOURCES_ATTR}>{"files":{},"images":{},"excerpts":[]}</script>
      <script type="application/json" ${RESOURCES_ATTR}>${RESOURCES_FIXTURE}</script>`;
    expect(readInjectedResources(doc)?.excerpts).toHaveLength(2);
    doc.body.innerHTML = "";
    expect(readInjectedResources(doc)).toBeNull();
  });

  it("interpolates bundled strings and bundles only the kit's keys", () => {
    expect(t("rich_block_rows_shown", { shown: 3, total: 9 })).toBe("3 of 9 rows");
    expect(t("no_such_key")).toBe("no_such_key");
    expect(Object.keys(STRINGS).every((k) => k.startsWith("rich_block_") || k.startsWith("rich_status_"))).toBe(true);
    expect(STRINGS.rich_block_doc_unavailable).toBeDefined();
  });
});

describe("the shadow stylesheet", () => {
  const defined = new Set([...DOC_THEME.matchAll(/(--cd-[a-z0-9-]+)\s*:/g)].map((m) => m[1]));

  it("maps app tokens only onto document tokens the theme defines", () => {
    for (const [name, value] of Object.entries(TOKEN_MAP)) {
      for (const m of value.matchAll(/var\(--cd-(?!kit-)([a-z0-9-]+), var\(--cd-kit-([a-z0-9-]+)\)\)/g)) {
        expect(defined.has(`--cd-${m[1]}`), `${name} -> --cd-${m[1]}`).toBe(true);
        expect(m[1]).toBe(m[2]);
      }
      expect(value, name).not.toMatch(/#[0-9a-f]{3,8}\b/i);
    }
  });

  it("carries the theme's light and dark defaults under kit names", () => {
    const css = themeDefaults(DOC_THEME);
    expect(css).not.toMatch(/:root/);
    expect(css).toMatch(/:host \{/);
    expect(css).toMatch(/prefers-color-scheme: dark\) \{\s*:host/);
    expect(css).not.toMatch(/--cd-(?!kit-)/);
    expect(shadowStylesheet(".x{}", THEME)).toContain(".x{}");
  });

  it("keeps coral to the plan's visible step and the recommended Choose button (D8)", () => {
    const coralUsers = Object.entries(TOKEN_MAP)
      .filter(([, v]) => v.includes("coral"))
      .map(([k]) => k);
    expect(coralUsers.sort()).toEqual(["--accent-dim", "--accent-primary", "--on-accent"]);
    for (const k of ["--data-highlight", "--status-running", "--accent-text", "--focus-ring"]) {
      expect(TOKEN_MAP[k]).toContain("--cd-primary");
    }
    expect(shadowStylesheet("", THEME)).toContain(":host(cd-plan) { --data-highlight: var(--accent-primary); }");
  });

  /** WCAG relative luminance of a #rrggbb colour. */
  const lum = (hex: string) => {
    const c = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255);
    const [r, g, b] = c.map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  const contrast = (a: string, b: string) => {
    const [x, y] = [lum(a), lum(b)];
    return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
  };
  const docToken = (mode: "light" | "dark", name: string) => {
    const [light, dark] = DOC_THEME.split("@media (prefers-color-scheme: dark)");
    const m = (mode === "light" ? light : dark).match(new RegExp(`${name}:\\s*(#[0-9a-fA-F]{6})`));
    if (!m) throw new Error(`${name} ${mode}`);
    return m[1];
  };

  it("draws coral that stands out from the document background in light and dark", () => {
    for (const mode of ["light", "dark"] as const) {
      const coral = THEME.coral[mode];
      for (const bg of ["--cd-bg", "--cd-surface"]) {
        // A filled mark (plan bar, button): 3:1 for non-text contrast.
        expect(contrast(coral.accent, docToken(mode, bg)), `${mode} ${bg}`).toBeGreaterThanOrEqual(3);
      }
      // The recommended button's label on coral.
      expect(contrast(coral.on, coral.accent), `${mode} label`).toBeGreaterThanOrEqual(4.5);
    }
  });
});
