// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import { safeUrlTransform } from "../../../utils/markdown";
import { actUi, cleanupUi, renderUi } from "../../ui/test-render";
import { MessageMarkdown } from "../MessageMarkdown";
import { DOC_ID } from "./docToolShapes.test-util";

const mocks = vi.hoisted(() => ({ openUrl: vi.fn(), openInEditor: vi.fn() }));
vi.mock("../../../services/tauri", () => mocks);

const url = `claudette-doc://${DOC_ID}/v12`;
const target = { documentId: DOC_ID, version: 12, compareTo: null };

beforeEach(() => {
  vi.clearAllMocks();
  useAppStore.setState({
    selectedWorkspaceId: "ws",
    documentPane: null,
    documentPaneWorkspaceId: null,
    openDocument: null,
    documentsOpen: false,
    claudetteChatOpen: false,
    claudetteChatDrawerOpen: false,
  });
});
afterEach(cleanupUi);

describe("document links in chat Markdown", () => {
  it("opens the linked version beside chat without navigating the webview or opening a file", async () => {
    const openFile = vi.fn(() => true);
    const { container } = await renderUi(
      <MessageMarkdown content={`[Read the **full investigation**](${url})`} onOpenFile={openFile} />,
    );
    const link = container.querySelector<HTMLButtonElement>('[role="link"]');
    expect(container.querySelector("[href]")).toBeNull();
    expect(link?.textContent).toBe("Read the full investigation");
    const click = new MouseEvent("click", { bubbles: true, cancelable: true });
    await actUi(() => {
      link?.dispatchEvent(click);
    });
    expect(click.defaultPrevented).toBe(true);
    expect(useAppStore.getState().documentPane).toEqual(target);
    expect(useAppStore.getState().documentPaneWorkspaceId).toBe("ws");
    expect(openFile).not.toHaveBeenCalled();
    expect(mocks.openInEditor).not.toHaveBeenCalled();
    expect(mocks.openUrl).not.toHaveBeenCalled();
  });

  it.each(["openClaudetteChat", "openClaudetteChatDrawer"] as const)(
    "opens the version in the library after %s",
    async (open) => {
      useAppStore.getState()[open]();
      const { container } = await renderUi(<MessageMarkdown content={`<${url}>`} />);
      await actUi(() => container.querySelector<HTMLButtonElement>('[role="link"]')?.click());
      expect(useAppStore.getState()).toMatchObject({
        documentsOpen: true,
        claudetteChatOpen: false,
        claudetteChatDrawerOpen: false,
        openDocument: target,
        documentPane: null,
      });
    },
  );

  it("links bare addresses in prose, leaving punctuation, code and existing links alone", async () => {
    const { container } = await renderUi(
      <MessageMarkdown content={`See ${url}. \`${url}\` [${url}](https://example.org)`} />,
    );
    expect(container.querySelector('[role="link"]')?.textContent).toBe(url);
    expect(Array.from(container.querySelectorAll("[href]"), (a) => a.getAttribute("href")))
      .toEqual(["https://example.org"]);
    expect(container.querySelector("code")?.textContent).toBe(url);
  });

  it("only admits local document versions as anchor destinations", () => {
    expect(safeUrlTransform(url, "href", { tagName: "a" })).toBe(url);
    expect(safeUrlTransform(url, "src", { tagName: "img" })).toBe("");
    for (const bad of [
      "claudette-doc://kit/blocks.js", "claudette-doc://bad/v1",
      `claudette-doc://received/${DOC_ID}/v1`, `${url}?q=1`, `${url}#x`, `${url}/more`,
      ...["", "v0", "v01", "v4294967296"].map((v) => `claudette-doc://${DOC_ID}/${v}`),
    ]) {
      expect(safeUrlTransform(bad, "href", { tagName: "a" }), bad).toBe("");
    }
  });
});
