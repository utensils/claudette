// @vitest-environment happy-dom

import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  enabled: true,
  readWorkspaceFile: vi.fn(),
  writeText: vi.fn((_text: string) => Promise.resolve()),
}));

vi.mock("./useRichBlocksEnabled", () => ({ useRichBlocksEnabled: () => mocks.enabled }));
vi.mock("../../../services/tauri", () => ({
  readWorkspaceFile: mocks.readWorkspaceFile,
  openUrl: vi.fn(),
  openInEditor: vi.fn(),
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: mocks.writeText }));
vi.mock("../../../utils/highlight", () => ({
  getCachedHighlight: vi.fn(() => null),
  highlightCode: vi.fn(() => Promise.resolve(null)),
}));
vi.mock("../MermaidBlock", () => ({
  MermaidBlock: ({ source }: { source: string }) => <div data-testid="mermaid">{source}</div>,
}));

import "../../../i18n";
import { RichBlock } from "./RichBlock";
import { StreamingContext } from "../StreamingContext";
import { HighlightedMessageMarkdown } from "../HighlightedMessageMarkdown";
import { MessageMarkdown } from "../MessageMarkdown";
import { useAppStore } from "../../../stores/useAppStore";
import type { RichBlockKind } from "./types";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const roots: Root[] = [];
const containers: HTMLElement[] = [];

async function render(node: ReactNode): Promise<HTMLElement> {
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

function block(kind: RichBlockKind, value: unknown, streaming = false) {
  const source = typeof value === "string" ? value : JSON.stringify(value);
  return (
    <StreamingContext.Provider value={streaming}>
      <RichBlock kind={kind} source={source} fallback={<pre data-testid="fallback">{source}</pre>} />
    </StreamingContext.Provider>
  );
}

function fence(lang: string, body: unknown): string {
  return `Intro\n\n\`\`\`${lang}\n${typeof body === "string" ? body : JSON.stringify(body)}\n\`\`\`\n`;
}

beforeEach(() => {
  mocks.enabled = true;
  mocks.readWorkspaceFile.mockReset();
  mocks.writeText.mockClear();
  useAppStore.setState({ selectedWorkspaceId: "ws-1" });
});

afterEach(async () => {
  for (const root of roots.splice(0).reverse()) {
    await act(async () => root.unmount());
  }
  for (const c of containers.splice(0)) c.remove();
});

const TABLE = {
  caption: "Slowest tests",
  columns: [
    { key: "test", label: "Test", mono: true },
    { key: "p50", label: "p50", unit: "s" },
    { key: "change", label: "Change", unit: "s", tone: "lower-is-better" },
  ],
  rows: [
    { test: "alpha", p50: 12, change: 1.5 },
    { test: "beta", p50: 41.2, change: -0.3 },
    { test: "gamma", p50: 22, change: 0 },
  ],
  sort: { key: "p50", dir: "desc" },
  limit: 2,
};

describe("RichBlock: blocks", () => {
  it("draws metric tiles with tone-coloured deltas and a sparkline", async () => {
    const c = await render(
      block("metrics", [
        { label: "CI median", value: "8m 42s", delta: "+1m 34s", tone: "worse", series: [1, 2, 3] },
        { label: "Flaky tests", value: 7 },
      ]),
    );
    expect(c.querySelector("figure[data-rich-block='metrics']")).toBeTruthy();
    expect(c.textContent).toContain("8m 42s");
    expect(c.textContent).toContain("Flaky tests");
    expect(c.querySelector("[data-tone='worse']")?.textContent).toBe("+1m 34s");
    expect(c.querySelectorAll("svg[width='56'] rect")).toHaveLength(3);
  });

  it("keeps zero-value sparkline bars inside the SVG viewport", async () => {
    const c = await render(block("metrics", [{ label: "Errors", value: 0, series: [0, 5, 0] }]));
    const rects = Array.from(c.querySelectorAll("svg[width='56'] rect"));
    expect(rects).toHaveLength(3);
    for (const r of rects) {
      const y = Number(r.getAttribute("y"));
      const h = Number(r.getAttribute("height"));
      expect(y + h).toBeLessThanOrEqual(20);
    }
  });

  it("draws a chart with its title, an accessible summary and the legend", async () => {
    const c = await render(
      block("chart", {
        type: "bar",
        title: "CI got 22% slower",
        x: ["Mon", "Tue", "Wed"],
        series: [{ name: "Median run", values: [7, 7.5, 8.7], unit: "m" }],
        highlight: { x: "Wed", label: "8m 42s today" },
      }),
    );
    expect(c.textContent).toContain("CI got 22% slower");
    const img = c.querySelector("[role='img']");
    expect(img?.getAttribute("aria-label")).toContain("Bar chart of Median run, 3 points from Mon to Wed");
    expect(img?.getAttribute("aria-label")).toContain("Highlighted: Wed");
    expect(c.textContent).toContain("8m 42s today");
    expect(c.querySelector("figcaption")?.textContent).toContain("Median run");
  });

  it("shows a tooltip and live summary with exact values on keyboard focus", async () => {
    const c = await render(
      block("chart", { type: "line", x: ["a", "b"], series: [{ name: "p95", values: [1.25, 2], unit: "s" }] }),
    );
    const img = c.querySelector("[role='img']") as HTMLElement;
    await act(async () => {
      img.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    expect(c.textContent).toContain("1.25s");
    expect(c.querySelector("div[aria-live='polite']")?.textContent).toContain("a: p95 1.25s");
  });

  it("anchors line chart edge x-labels inward and omits y-axis unit when series units differ", async () => {
    const c = await render(
      block("chart", {
        type: "line",
        x: ["Nov 10", "Nov 11", "Nov 12"],
        series: [
          { name: "Latency", values: [100, 120, 140], unit: "ms" },
          { name: "Error rate", values: [1, 2, 3], unit: "%" },
        ],
      }),
    );
    const texts = Array.from(c.querySelectorAll("svg text"));
    const firstX = texts.find((t) => t.textContent === "Nov 10");
    const lastX = texts.find((t) => t.textContent === "Nov 12");
    expect(firstX?.getAttribute("text-anchor")).toBe("start");
    expect(lastX?.getAttribute("text-anchor")).toBe("end");
    // Y-axis ticks should not claim "ms" when series have mixed units.
    const yTicks = texts.filter((t) => t.getAttribute("text-anchor") === "end" && t !== lastX);
    expect(yTicks.some((t) => t.textContent?.includes("ms"))).toBe(false);
  });

  it("draws status rows with AgentStatus glyphs", async () => {
    const c = await render(
      block("status", {
        items: [
          { name: "typecheck", state: "done", meta: "1m 02s" },
          { name: "test-ui", state: "failed" },
          { name: "odd", state: "mystery" },
        ],
      }),
    );
    expect(c.textContent).toContain("typecheck");
    expect(c.textContent).toContain("1m 02s");
    const labels = Array.from(c.querySelectorAll("[role='img']")).map((n) => n.getAttribute("aria-label"));
    expect(labels).toEqual(["Done", "Failed", "mystery"]);
  });

  it("toggles the source view", async () => {
    const c = await render(block("status", { items: [{ name: "a", state: "done" }] }));
    expect(c.querySelector("[data-testid='fallback']")).toBeNull();
    await click(c.querySelector("button[aria-pressed]"));
    expect(c.querySelector("[data-testid='fallback']")).toBeTruthy();
  });
});

describe("RichBlock: table", () => {
  it("sorts, limits and right-aligns numbers", async () => {
    const c = await render(block("table", TABLE));
    const firstCells = () => Array.from(c.querySelectorAll("tbody tr td:first-child")).map((td) => td.textContent);
    expect(firstCells()).toEqual(["beta", "gamma"]);
    expect(c.textContent).toContain("2 of 3 rows");
    const ths = c.querySelectorAll("th");
    expect(ths[1].getAttribute("aria-sort")).toBe("descending");
    expect(c.textContent).toContain("41.2s");
    expect(c.textContent).toContain("−0.3s");

    await click(ths[1].querySelector("button"));
    expect(ths[1].getAttribute("aria-sort")).toBe("ascending");
    expect(firstCells()).toEqual(["alpha", "gamma"]);

    await click(Array.from(c.querySelectorAll("button")).find((b) => b.textContent === "Show all"));
    expect(firstCells()).toEqual(["alpha", "gamma", "beta"]);
  });

  it("colours change cells by tone", async () => {
    const c = await render(block("table", { ...TABLE, limit: undefined }));
    const rows = Array.from(c.querySelectorAll("tbody tr"));
    const change = (name: string) =>
      rows.find((r) => r.firstElementChild?.textContent === name)?.lastElementChild?.className ?? "";
    expect(change("alpha")).toMatch(/bad/);
    expect(change("beta")).toMatch(/good/);
    expect(change("gamma")).not.toMatch(/good|bad/);
  });

  it("copies all rows as CSV", async () => {
    const c = await render(block("table", TABLE));
    await click(c.querySelector("button[aria-label='Copy data']"));
    expect(mocks.writeText).toHaveBeenCalledWith(
      "Test,p50 (s),Change (s)\nbeta,41.2,-0.3\ngamma,22,0\nalpha,12,1.5",
    );
  });

  it("reads rows from a workspace file", async () => {
    mocks.readWorkspaceFile.mockResolvedValue({
      path: "data/t.csv",
      content: "test,p50,change\nx,3,1\ny,9,-1\nzeta,4",
      is_binary: false,
      size_bytes: 10,
      truncated: true,
      is_symlink: false,
    });
    const c = await render(block("table", { columns: TABLE.columns, source: "data/t.csv" }));
    expect(mocks.readWorkspaceFile).toHaveBeenCalledWith("ws-1", "data/t.csv");
    expect(c.textContent).toContain("x");
    expect(c.textContent).toContain("9s");
    expect(c.textContent).toContain("too large to read whole");
    expect(c.textContent).not.toContain("Showing the first");
    // The cut-short last row is dropped rather than shown half-read.
    expect(c.textContent).not.toContain("zeta");
  });

  it("shows a read failure as an error card", async () => {
    mocks.readWorkspaceFile.mockRejectedValue(new Error("not found"));
    const c = await render(block("table", { columns: TABLE.columns, source: "missing.csv" }));
    expect(c.textContent).toContain("Couldn't draw this table");
    expect(c.textContent).toContain("Couldn't read missing.csv: not found");
  });

  it("refuses a path outside the workspace without reading it", async () => {
    const c = await render(block("table", { columns: TABLE.columns, source: "../x.csv" }));
    expect(mocks.readWorkspaceFile).not.toHaveBeenCalled();
    expect(c.querySelector("[role='alert']")?.textContent).toBe('source leaves the workspace ("..")');
    expect(c.querySelector("[data-testid='fallback']")).toBeTruthy();
  });
});

describe("RichBlock: streaming and errors", () => {
  const broken = '{"type": "bar", "x": ["a"], "series": [{"name": "s", "values": ["n/a"]}]}';

  it("shows a skeleton for an unparseable block while streaming", async () => {
    const c = await render(block("chart", '{"type": "bar", "x": [', true));
    expect(c.querySelector("[data-rich-block-state='drawing']")).toBeTruthy();
    expect(c.textContent).toContain("Drawing chart…");
    expect(c.querySelector("[role='alert']")).toBeNull();
  });

  it("shows the error card once the message is complete", async () => {
    const c = await render(block("chart", broken, false));
    expect(c.textContent).toContain("Couldn't draw this chart");
    expect(c.querySelector("[role='alert']")?.textContent).toBe(
      'series[0].values[0] is "n/a", expected a number',
    );
    expect(c.querySelector("[data-testid='fallback']")).toBeTruthy();
  });

  it("draws a valid block even mid-stream", async () => {
    const c = await render(block("status", { items: [{ name: "a", state: "done" }] }, true));
    expect(c.querySelector("[data-rich-block='status'] li")).toBeTruthy();
  });

  it("renders the plain code block when the setting is off", async () => {
    mocks.enabled = false;
    const c = await render(block("status", { items: [{ name: "a", state: "done" }] }));
    expect(c.querySelector("figure")).toBeNull();
    expect(c.querySelector("[data-testid='fallback']")).toBeTruthy();
  });
});

describe("markdown routing", () => {
  it("routes rich fences to RichBlock regardless of fence tag case", async () => {
    const c = await render(<MessageMarkdown content={fence("Status", { items: [{ name: "lint", state: "done" }] })} />);
    expect(c.querySelector("figure[data-rich-block='status']")).toBeTruthy();
    expect(c.querySelector("pre")).toBeNull();
  });

  it("skips rich blocks during in-chat search highlighting", async () => {
    const md = `Lint passed\n\n\`\`\`status\n${JSON.stringify({ items: [{ name: "lint", state: "done" }] })}\n\`\`\`\n`;
    const c = await render(<HighlightedMessageMarkdown content={md} query="lint" />);
    const marks = c.querySelectorAll("mark.cc-search-match");
    expect(marks).toHaveLength(1);
    expect(c.querySelector("figure[data-rich-block='status'] mark.cc-search-match")).toBeNull();
  });

  it("keeps mermaid fences on MermaidBlock", async () => {
    const c = await render(<MessageMarkdown content={fence("mermaid", "graph TD; A-->B")} />);
    expect(c.querySelector("[data-testid='mermaid']")?.textContent).toBe("graph TD; A-->B");
  });

  it("leaves other languages as code blocks", async () => {
    const c = await render(<MessageMarkdown content={fence("json", { a: 1 })} />);
    expect(c.querySelector("figure")).toBeNull();
    expect(c.querySelector("pre code")?.textContent).toContain('{"a":1}');
  });

  it("renders a rich fence as a code block when the setting is off", async () => {
    mocks.enabled = false;
    const c = await render(<MessageMarkdown content={fence("chart", { type: "bar" })} />);
    expect(c.querySelector("figure")).toBeNull();
    expect(c.querySelector("pre code.language-chart")).toBeTruthy();
  });

  it("shows the code block under the error card for an invalid fence", async () => {
    const c = await render(<MessageMarkdown content={fence("chart", { type: "pie" })} />);
    expect(c.querySelector("[role='alert']")?.textContent).toContain('type is "pie"');
    expect(c.querySelector("pre code.language-chart")).toBeTruthy();
  });
});
