// @vitest-environment happy-dom

import { readFileSync } from "node:fs";
import { join } from "node:path";
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BlockView } from "./BlockView";
import { BlockHostProvider, DEFAULT_BLOCK_HOST, type BlockHost, type CodeExcerpt } from "./host";
import { parseRichBlock } from "./parse";
import type { RichBlockKind } from "./types";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const roots: Root[] = [];
const containers: HTMLElement[] = [];

const EXCERPT: CodeExcerpt = {
  commit: "3f9c2a1deadbeef3f9c2a1deadbeef3f9c2a1dea",
  head_commit: "aaaaaaa0000000aaaaaaa0000000aaaaaaa00000",
  lines: [
    { n: 41, text: "fn tick() {" },
    { n: 42, text: "    old();" },
    { n: 43, text: "}" },
  ],
  total_lines: 90,
  changed_at_head: false,
  exists_at_commit: true,
  exists_at_head: true,
};

function makeHost(over: Partial<BlockHost> = {}): BlockHost {
  return {
    ...DEFAULT_BLOCK_HOST,
    t: (key, params) => (params ? `${key} ${JSON.stringify(params)}` : key),
    now: () => new Date(2026, 11, 9, 12), // Wednesday
    ...over,
  };
}

async function render(kind: RichBlockKind, json: unknown, host: BlockHost = makeHost()): Promise<HTMLElement> {
  const parsed = parseRichBlock(kind, JSON.stringify(json));
  if (!parsed.ok) throw new Error(parsed.error);
  return mount(
    <BlockHostProvider host={host}>
      <BlockView spec={parsed.spec} fallback={<pre data-testid="fallback" />} />
    </BlockHostProvider>,
  );
}

async function mount(node: ReactNode): Promise<HTMLElement> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  roots.push(root);
  containers.push(container);
  await act(async () => {
    root.render(node);
  });
  return container;
}

async function click(el: Element | null | undefined) {
  if (!el) throw new Error("element not found");
  await act(async () => {
    el.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
  });
}

afterEach(async () => {
  for (const root of roots.splice(0).reverse()) await act(async () => root.unmount());
  for (const c of containers.splice(0)) c.remove();
});

describe("callout", () => {
  it("shows a glyph and a word for every kind", async () => {
    for (const kind of ["ask", "risk", "note", "caveat"]) {
      const c = await render("callout", { kind, text: "T", by: "Friday" });
      const box = c.querySelector(`[data-callout='${kind}']`);
      expect(box?.querySelector("svg[data-icon]")).toBeTruthy();
      expect(box?.textContent).toContain(`rich_block_callout_${kind}`);
      expect(box?.textContent).toContain("T");
      expect(box?.textContent).toContain("Friday");
    }
  });
});

const CHOICE = {
  caption: "Missed runs",
  criteria: ["Risk", "Size"],
  options: [
    { id: "A", name: "Skip", cells: ["None", "Docs"] },
    { id: "B", name: "Catch up", cells: ["Low", "180 lines"], recommended: true },
    { id: "C", name: "launchd", cells: ["Two", "Big"] },
  ],
};

describe("choice", () => {
  it("badges only the recommended option and makes only its button primary", async () => {
    const c = await render("choice", CHOICE, makeHost({ choose: vi.fn() }));
    const table = c.querySelector("[data-choice-layout='table']")!;
    expect(table.textContent?.match(/rich_block_recommended/g)).toHaveLength(1);
    expect(table.querySelectorAll("tbody tr")).toHaveLength(2);
    const primary = Array.from(c.querySelectorAll("button[data-choose]")).filter((b) => b.hasAttribute("data-primary"));
    expect(primary.map((b) => b.getAttribute("data-choose"))).toEqual(["B"]);
  });

  it("hands Choose to the host with the option and caption, and does nothing else", async () => {
    const choose = vi.fn();
    const c = await render("choice", CHOICE, makeHost({ choose }));
    await click(c.querySelector("button[data-choose='C']"));
    expect(choose).toHaveBeenCalledExactlyOnceWith({ optionId: "C", optionName: "launchd", caption: "Missed runs" });
  });

  it("names every Choose button and stacks cards for narrow containers", async () => {
    const c = await render("choice", CHOICE, makeHost({ choose: vi.fn() }));
    for (const b of Array.from(c.querySelectorAll("button[data-choose]"))) {
      expect(b.getAttribute("aria-label")).toContain("rich_block_choose_named");
    }
    expect(c.querySelectorAll("[data-choice-layout='cards'] > li")).toHaveLength(3);
  });

  it("draws no Choose buttons when the host has no Choose", async () => {
    const c = await render("choice", CHOICE);
    expect(c.querySelector("button[data-choose]")).toBeNull();
    expect(c.querySelector("table")).toBeTruthy();
  });
});

describe("decision", () => {
  it("lists the record and omits empty parts", async () => {
    const c = await render("decision", { decided: "B", because: "no helper", rejected: ["A", "C"], supersedes: "doc-1" });
    const text = c.textContent ?? "";
    expect(text).toContain("no helper");
    expect(text).toContain("rich_block_decision_rejected");
    expect(text).toContain("doc-1");
    expect(text).not.toContain("rich_block_decision_revisit_if");
  });
});

describe("plan", () => {
  const PLAN = {
    caption: "This week",
    unit: "day",
    steps: [
      { name: "Catch up", start: "Mon", days: 2 },
      { name: "Ship", start: "Thu", days: 1, visible: true },
    ],
  };
  it("draws one bar per step, coral only on the visible one, and a today line", async () => {
    const c = await render("plan", PLAN);
    const bars = Array.from(c.querySelectorAll("[role='img']"));
    expect(bars).toHaveLength(2);
    expect(bars.map((b) => b.hasAttribute("data-visible"))).toEqual([false, true]);
    expect(bars[1].getAttribute("aria-label")).toContain("rich_block_plan_visible");
    const today = c.querySelector("[data-plan-today]") as HTMLElement;
    // Wednesday of a five-day axis: the middle of the third column.
    expect(today).toBeTruthy();
    expect(c.querySelector("[style*='--plan-today: 0.5']")).toBeTruthy();
  });
  it("moves the today line with the host clock", async () => {
    // Monday 09:00: 9/24 of the first of five columns.
    const c = await render("plan", PLAN, makeHost({ now: () => new Date(2026, 11, 7, 9) }));
    expect(c.querySelector("[style*='--plan-today: 0.075;']")).toBeTruthy();
  });
  it("puts the today line at the current moment of the day, in local time", async () => {
    // Thursday 00:12 on the weekday axis (Mon..Fri, five columns): just past the start of the fourth column.
    const c = await render("plan", PLAN, makeHost({ now: () => new Date(2026, 11, 10, 0, 12) }));
    const style = (c.querySelector("[style*='--plan-today']") as HTMLElement).getAttribute("style") ?? "";
    const today = Number(/--plan-today:\s*([\d.]+)/.exec(style)?.[1]);
    expect(today).toBeCloseTo((3 + 12 / 1440) / 5, 6);
  });
});

describe("compare and annotate", () => {
  const images: Partial<BlockHost> = { readImage: vi.fn(async (p: string) => `data:image/png;base64,${p}`) };

  it("shows both sides with their labels and alt text", async () => {
    const c = await render(
      "compare",
      { before: "a.png", after: "b.png", labels: ["Old", "New"], alt: ["old screen", "new screen"] },
      makeHost(images),
    );
    const imgs = Array.from(c.querySelectorAll("img"));
    expect(imgs.map((i) => i.getAttribute("alt"))).toEqual(["old screen", "new screen"]);
    expect(imgs.map((i) => i.getAttribute("src"))).toEqual(["data:image/png;base64,a.png", "data:image/png;base64,b.png"]);
    expect(c.textContent).toContain("Old");
    expect(c.textContent).toContain("new screen");
  });

  it("slider mode has a named range control", async () => {
    const c = await render("compare", { before: "a.png", after: "b.png", mode: "slider" }, makeHost(images));
    const range = c.querySelector("input[type='range']");
    expect(range?.getAttribute("aria-label")).toContain("rich_block_compare_slider");
  });

  it("compares two text files", async () => {
    const readTextFile = vi.fn(async (p: string) => ({ content: `content of ${p}`, is_binary: false, truncated: false }));
    const c = await render("compare", { before: "a.rs", after: "b.rs" }, makeHost({ readTextFile }));
    expect(c.textContent).toContain("content of a.rs");
    expect(c.textContent).toContain("content of b.rs");
  });

  it("gives each text pane an accessible name", async () => {
    const readTextFile = vi.fn(async () => ({ content: "x", is_binary: false, truncated: false }));
    const c = await render("compare", { before: "a.rs", after: "b.rs", alt: ["old", "new"] }, makeHost({ readTextFile }));
    const names = Array.from(c.querySelectorAll("pre[role='group']")).map((p) => p.getAttribute("aria-label"));
    expect(names).toEqual(["rich_block_compare_before: old", "rich_block_compare_after: new"]);
  });

  it("shows an error card when a side cannot be read", async () => {
    const c = await render(
      "compare",
      { before: "a.png", after: "b.png" },
      makeHost({ readImage: vi.fn(() => Promise.reject(new Error("gone"))) }),
    );
    expect(c.querySelector("[role='alert']")?.textContent).toContain("gone");
  });

  it("annotate numbers pins in percent and lists the notes below", async () => {
    const c = await render(
      "annotate",
      { image: "s.png", alt: "shot", pins: [{ x: 10, y: 20, text: "Badge" }, { x: 50, y: 60, text: "Stop" }] },
      makeHost(images),
    );
    const pins = Array.from(c.querySelectorAll("[data-pin]")) as HTMLElement[];
    expect(pins.map((p) => [p.style.left, p.style.top])).toEqual([["10%", "20%"], ["50%", "60%"]]);
    expect(Array.from(c.querySelectorAll("ol li")).map((li) => li.textContent)).toEqual(["1Badge", "2Stop"]);
    expect(c.querySelector("img")?.getAttribute("alt")).toBe("shot");
  });
});

describe("an image that does not decode", () => {
  const images: Partial<BlockHost> = { readImage: vi.fn(async () => "data:image/png;base64,AAAA") };
  const fail = async (img: Element | null) => {
    await act(async () => {
      img?.dispatchEvent(new Event("error"));
    });
  };

  it("annotate draws its error frame, not an empty box", async () => {
    const c = await render("annotate", { image: "s.png", pins: [{ x: 1, y: 1, text: "a" }] }, makeHost(images));
    await fail(c.querySelector("img"));
    expect(c.querySelector("[data-rich-block='annotate'][data-rich-block-state='error']")).toBeTruthy();
    expect(c.textContent).toContain("rich_block_image_failed");
    expect(c.querySelector("img")).toBeNull();
  });

  it("compare draws its error frame, not an empty pane", async () => {
    const c = await render("compare", { before: "a.png", after: "b.png" }, makeHost(images));
    await fail(c.querySelector("img"));
    expect(c.querySelector("[data-rich-block='compare'][data-rich-block-state='error']")).toBeTruthy();
    expect(c.textContent).toContain("rich_block_image_failed");
  });
});

describe("the new blocks undo the transcript's markdown styles", () => {
  const css = (name: string) => readFileSync(join(process.cwd(), "src/components/blocks", `${name}.module.css`), "utf8");

  it.each([
    ["ChoiceBlock", /\.cards > li::before\s*\{\s*content:\s*none/],
    ["DecisionBlock", /\.rejected > li::before\s*\{\s*content:\s*none/],
    ["PlanBlock", /\.steps > li::before\s*\{\s*content:\s*none/],
    ["AnnotateBlock", /\.notes > li::before\s*\{\s*content:\s*none/],
  ])("%s drops the coral list marker", (name, rule) => {
    expect(css(name)).toMatch(rule);
  });

  it("the plan's step rows line up with its axis under the transcript's list padding", () => {
    // The transcript pads ol and li (`.body :where(ol)`, one class). The
    // today line is placed against the axis row, so the step list must not
    // move: its resets need two classes to win regardless of stylesheet order.
    const plan = css("PlanBlock");
    expect(plan).toMatch(/\.plan \.steps\s*\{[^}]*margin:\s*0;[^}]*padding:\s*0;/);
    expect(plan).toMatch(/\.plan \.steps > li\s*\{[^}]*margin:\s*0;[^}]*padding:\s*0;/);
  });

  it("the choice table is sentence case on a neutral ground", () => {
    const table = css("ChoiceBlock");
    expect(table).toMatch(/text-transform:\s*none/);
    expect(table).toMatch(/letter-spacing:\s*normal/);
    expect(table).toMatch(/\.table \.rec\s*\{/);
  });
});

describe("code", () => {
  const SPEC = { path: "src/tick.rs", commit: "3f9c2a1", lines: [41, 43], highlight: [42, 42] };

  it("shows path, short commit, range, highlight and the footer", async () => {
    const readCodeExcerpt = vi.fn(async () => EXCERPT);
    const openFile = vi.fn();
    const c = await render("code", SPEC, makeHost({ readCodeExcerpt, openFile }));
    expect(readCodeExcerpt).toHaveBeenCalledWith({ path: "src/tick.rs", commit: "3f9c2a1", from: 41, to: 43, diffFrom: undefined });
    const caption = c.querySelector("figcaption")!.textContent!;
    expect(caption).toContain("src/tick.rs");
    expect(caption).toContain('"sha":"3f9c2a1"');
    expect(Array.from(c.querySelectorAll("[data-highlight]")).map((l) => l.textContent)).toEqual(["42    old();\n"]);
    const footer = c.textContent!;
    expect(footer).toContain("rich_block_code_pinned");
    expect(footer).toContain("rich_block_code_unchanged");
    await click(Array.from(c.querySelectorAll("button")).find((b) => b.textContent === "rich_block_code_open"));
    expect(openFile).toHaveBeenCalledWith("src/tick.rs", 42);
  });

  it("offers the current lines when the range changed at HEAD", async () => {
    const changed: CodeExcerpt = {
      ...EXCERPT,
      changed_at_head: true,
      head_lines: [{ n: 41, text: "fn tick_v2() {" }],
    };
    const c = await render("code", SPEC, makeHost({ readCodeExcerpt: async () => changed }));
    expect(c.textContent).toContain("rich_block_code_changed");
    expect(c.textContent).not.toContain("fn tick_v2");
    await click(Array.from(c.querySelectorAll("button")).find((b) => b.textContent === "rich_block_code_show_current"));
    expect(c.textContent).toContain("fn tick_v2");
    expect(c.textContent).not.toContain("old();");
  });

  it("draws diff lines when the host returns them", async () => {
    const diff: CodeExcerpt = {
      ...EXCERPT,
      diff: {
        from: "abcdef0",
        lines: [
          { kind: "context", old_n: 41, new_n: 41, text: "a" },
          { kind: "remove", old_n: 42, text: "b" },
          { kind: "add", new_n: 42, text: "c" },
        ],
      },
    };
    const c = await render("code", { ...SPEC, diff: { from: "abcdef0" } }, makeHost({ readCodeExcerpt: async () => diff }));
    expect(c.querySelectorAll("[data-kind='add']")).toHaveLength(1);
    expect(c.querySelectorAll("[data-kind='del']")).toHaveLength(1);
  });

  it("shows an error when the file is not at the commit or cannot be read", async () => {
    const missing = await render("code", SPEC, makeHost({ readCodeExcerpt: async () => ({ ...EXCERPT, exists_at_commit: false }) }));
    expect(missing.querySelector("[role='alert']")?.textContent).toContain("rich_block_code_missing");
    const failed = await render("code", SPEC, makeHost({ readCodeExcerpt: () => Promise.reject(new Error("no git")) }));
    expect(failed.querySelector("[role='alert']")?.textContent).toContain("no git");
  });

  it("hides Open in editor without an openFile host", async () => {
    const c = await render("code", SPEC, makeHost({ readCodeExcerpt: async () => EXCERPT }));
    expect(c.textContent).not.toContain("rich_block_code_open");
  });
});

describe("source line: existing fences without a source (D23)", () => {
  it("show the quiet line and still draw their data", async () => {
    const metrics = await render("metrics", [{ label: "Flaky", value: 7 }]);
    expect(metrics.querySelector("[data-source='missing']")).toBeTruthy();
    expect(metrics.textContent).toContain("Flaky");
    const chart = await render("chart", { type: "bar", x: ["a", "b"], series: [{ name: "Runs", values: [1, 2] }] });
    expect(chart.querySelector("[data-source='missing']")).toBeTruthy();
    expect(chart.querySelector("[role='img']")).toBeTruthy();
    const table = await render("table", { columns: [{ key: "t", label: "Test" }], rows: [{ t: "alpha" }] });
    expect(table.querySelector("[data-source='missing']")).toBeTruthy();
    expect(table.querySelector("tbody td")?.textContent).toBe("alpha");
  });
});

describe("source line", () => {
  it("cites a source and as_of, or says there is none", async () => {
    const tiles = [{ label: "Runs", value: 41 }];
    const cited = await render("metrics", { tiles, source: "scheduler_runs", as_of: "Dec 9" });
    expect(cited.querySelector("[data-source='given']")?.textContent).toContain("scheduler_runs");
    expect(cited.textContent).toContain("Dec 9");
    const none = await render("metrics", tiles);
    expect(none.querySelector("[data-source='missing']")?.textContent).toContain("rich_block_no_source");
  });
  it("table citation and file source both show", async () => {
    const cols = [{ key: "a" }];
    const cited = await render("table", { columns: cols, rows: [{ a: 1 }], source: { label: "runs table" } });
    expect(cited.querySelector("[data-source='given']")?.textContent).toContain("runs table");
  });
});
