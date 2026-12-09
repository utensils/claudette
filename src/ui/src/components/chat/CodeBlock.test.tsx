// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import "../../i18n";

import { CodeBlock } from "./CodeBlock";
import { HighlightedMessageMarkdown } from "./HighlightedMessageMarkdown";
import { MessageMarkdown } from "./MessageMarkdown";
import { ScrollContext } from "./ScrollContext";
import {
  CODE_BLOCK_COLLAPSE_MAX_HEIGHT_PX,
  CODE_BLOCK_COLLAPSE_MIN_LINES,
  countCodeBlockLines,
  extractCodeBlockText,
  matchesCodeBlockSearch,
  shouldCollapseByLineCount,
} from "./codeBlockCollapse";

const { copiedTexts } = vi.hoisted(() => ({
  copiedTexts: [] as string[],
}));

(
  globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: vi.fn(async (text: string) => {
    copiedTexts.push(text);
  }),
}));

vi.mock("../../utils/highlight", () => ({
  getCachedHighlight: () => null,
  highlightCode: async () => null,
}));

const mountedRoots: Root[] = [];
const mountedContainers: HTMLElement[] = [];

async function render(node: React.ReactNode): Promise<HTMLElement> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  mountedRoots.push(root);
  mountedContainers.push(container);
  await act(async () => {
    root.render(node);
  });
  return container;
}

function makeLines(count: number, prefix = "line"): string {
  return Array.from({ length: count }, (_, i) => `${prefix} ${i + 1}`).join("\n");
}

function makeFence(body: string, lang = ""): string {
  return `\`\`\`${lang}\n${body}\n\`\`\``;
}

beforeEach(() => {
  copiedTexts.length = 0;
});

afterEach(async () => {
  for (const root of mountedRoots.splice(0).reverse()) {
    await act(async () => {
      root.unmount();
    });
  }
  for (const container of mountedContainers.splice(0)) {
    container.remove();
  }
  vi.restoreAllMocks();
});

describe("codeBlockCollapse pure helpers", () => {
  it("counts lines while stripping a single trailing markdown newline", () => {
    expect(countCodeBlockLines("")).toBe(0);
    expect(countCodeBlockLines("\n")).toBe(0);
    expect(countCodeBlockLines("one")).toBe(1);
    expect(countCodeBlockLines("one\n")).toBe(1);
    expect(countCodeBlockLines("one\ntwo\n")).toBe(2);
    expect(countCodeBlockLines("one\r\ntwo\r\n")).toBe(2);
  });

  it("extracts nested element text recursively", () => {
    expect(
      extractCodeBlockText(
        <code>
          <span>hello </span>
          {"world"}
        </code>,
      ),
    ).toBe("hello world");
  });

  it("collapses strictly above the line-count threshold", () => {
    expect(shouldCollapseByLineCount(CODE_BLOCK_COLLAPSE_MIN_LINES)).toBe(false);
    expect(shouldCollapseByLineCount(CODE_BLOCK_COLLAPSE_MIN_LINES + 1)).toBe(true);
  });

  it("matches search queries case-insensitively with regex characters escaped", () => {
    expect(matchesCodeBlockSearch("const x = a.b(1);", "A.B(")).toBe(true);
    expect(matchesCodeBlockSearch("const x = a_b(1);", "a.b(")).toBe(false);
    expect(matchesCodeBlockSearch("anything", "")).toBe(false);
  });
});

describe("CodeBlock collapsible preview", () => {
  it("leaves non-chat MessageMarkdown blocks uncollapsed by default", async () => {
    const body = makeLines(30);
    const container = await render(<MessageMarkdown content={makeFence(body, "markdown")} />);

    expect(container.querySelector("[data-code-block-collapsible]")).toBeNull();
    expect(container.querySelector("button[aria-expanded]")).toBeNull();
    expect(container.querySelector('button[aria-label="Copy code"]')).toBeTruthy();
  });

  it("does not collapse short blocks inside chat messages", async () => {
    const body = makeLines(CODE_BLOCK_COLLAPSE_MIN_LINES);
    const container = await render(
      <HighlightedMessageMarkdown
        content={makeFence(body, "ts")}
        query=""
        collapsibleCodeBlocks
      />,
    );

    const wrapper = container.querySelector("[data-code-block-collapsible]");
    expect(wrapper?.getAttribute("data-code-block-collapsible")).toBe("false");
    expect(wrapper?.getAttribute("data-code-block-collapsed")).toBe("false");
    expect(container.querySelector("button[aria-expanded]")).toBeNull();
  });

  it("collapses large fenced text and code blocks in chat and expands/collapses on click", async () => {
    const body = makeLines(40);
    const suppressNextAutoScrollRef = { current: false };
    const container = await render(
      <ScrollContext.Provider
        value={{ handleContentChanged: () => {}, suppressNextAutoScrollRef }}
      >
        <HighlightedMessageMarkdown
          content={makeFence(body, "markdown")}
          query=""
          collapsibleCodeBlocks
        />
      </ScrollContext.Provider>,
    );

    const wrapper = container.querySelector("[data-code-block-collapsible]");
    expect(wrapper?.getAttribute("data-code-block-collapsible")).toBe("true");
    expect(wrapper?.getAttribute("data-code-block-collapsed")).toBe("true");

    const toggle = container.querySelector("button[aria-expanded]") as HTMLButtonElement;
    expect(toggle).toBeTruthy();
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(toggle.textContent).toContain("Expand");
    expect(toggle.textContent).toContain("40 lines");

    await act(async () => {
      toggle.click();
    });

    expect(suppressNextAutoScrollRef.current).toBe(true);
    expect(wrapper?.getAttribute("data-code-block-collapsed")).toBe("false");
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(toggle.textContent).toContain("Collapse");

    await act(async () => {
      toggle.click();
    });

    expect(wrapper?.getAttribute("data-code-block-collapsed")).toBe("true");
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
  });

  it("copies the full untruncated block text while collapsed", async () => {
    const body = makeLines(45, "prompt line");
    const container = await render(
      <HighlightedMessageMarkdown
        content={makeFence(body)}
        query=""
        collapsibleCodeBlocks
      />,
    );

    const wrapper = container.querySelector("[data-code-block-collapsible]");
    expect(wrapper?.getAttribute("data-code-block-collapsed")).toBe("true");

    const copyBtn = container.querySelector(
      'button[aria-label="Copy code"]',
    ) as HTMLButtonElement;
    expect(copyBtn).toBeTruthy();

    await act(async () => {
      copyBtn.click();
      await Promise.resolve();
    });

    expect(copiedTexts).toHaveLength(1);
    expect(copiedTexts[0].trim()).toBe(body);
    expect(copiedTexts[0]).toContain("prompt line 1");
    expect(copiedTexts[0]).toContain("prompt line 45");
    expect(copiedTexts[0]).not.toContain("Expand");
    expect(copiedTexts[0]).not.toContain("45 lines");
  });

  it("auto-expands collapsed blocks when chat search matches inside and excludes toggle chrome from highlights", async () => {
    const body = `${makeLines(25, "intro")}\nunique-needle-value\n${makeLines(10, "outro")}`;
    const content = makeFence(body, "text");

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    mountedRoots.push(root);
    mountedContainers.push(container);

    await act(async () => {
      root.render(
        <HighlightedMessageMarkdown
          content={content}
          query=""
          collapsibleCodeBlocks
        />,
      );
    });

    const wrapper = container.querySelector("[data-code-block-collapsible]");
    expect(wrapper?.getAttribute("data-code-block-collapsed")).toBe("true");

    // Searching for text inside the block expands it and highlights the match.
    await act(async () => {
      root.render(
        <HighlightedMessageMarkdown
          content={content}
          query="unique-needle"
          collapsibleCodeBlocks
        />,
      );
    });

    expect(wrapper?.getAttribute("data-code-block-collapsed")).toBe("false");
    const marks = container.querySelectorAll("mark.cc-search-match");
    expect(marks.length).toBeGreaterThan(0);
    expect(marks[0].textContent).toBe("unique-needle");

    // Searching for "Expand" or "lines" must never highlight the toggle button chrome.
    await act(async () => {
      root.render(
        <HighlightedMessageMarkdown
          content={content}
          query="Expand"
          collapsibleCodeBlocks
        />,
      );
    });

    expect(wrapper?.getAttribute("data-code-block-collapsed")).toBe("true");
    const toggle = container.querySelector("button[aria-expanded]");
    expect(toggle?.querySelector("mark.cc-search-match")).toBeNull();
  });

  it("collapses wrapped blocks with few newlines when rendered scrollHeight exceeds the height cap", async () => {
    vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockReturnValue(
      CODE_BLOCK_COLLAPSE_MAX_HEIGHT_PX + 80,
    );

    const container = await render(
      <CodeBlock collapsible>
        <code>{"A single very long wrapped paragraph without many newlines."}</code>
      </CodeBlock>,
    );

    const wrapper = container.querySelector("[data-code-block-collapsible]");
    expect(wrapper?.getAttribute("data-code-block-collapsible")).toBe("true");
    expect(wrapper?.getAttribute("data-code-block-collapsed")).toBe("true");

    // Because collapse came from wrapping rather than line count, omit a misleading "1 line" badge.
    const toggle = container.querySelector("button[aria-expanded]");
    expect(toggle?.textContent).toBe("Expand");
  });
});
