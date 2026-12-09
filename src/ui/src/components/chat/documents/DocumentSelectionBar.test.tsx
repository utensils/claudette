// @vitest-environment happy-dom

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import "../../../i18n";
import { useAppStore } from "../../../stores/useAppStore";
import type { Workspace } from "../../../types/workspace";
import { cleanupUi, renderUi } from "../../ui/test-render";
import { DocumentSelectionBar } from "./DocumentSelectionBar";

const mocks = vi.hoisted(() => ({ writeText: vi.fn(async (_text: string) => {}) }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: mocks.writeText }));

const DOC = "3f1c2a4e-9b7d-4c1a-8e2f-0a1b2c3d4e5f";
const WS = "ws-1";
const SESSION = "session-1";
const shown = { documentId: DOC, version: 3, title: "Plan" };

function workspace(remote: string | null): Workspace {
  return {
    id: WS,
    repository_id: "r1",
    name: "ws",
    branch_name: "branch",
    worktree_path: null,
    status: "Active",
    agent_status: "Idle",
    status_line: "",
    created_at: "2026-01-01T00:00:00Z",
    sort_order: 0,
    input_values: null,
    remote_connection_id: remote,
  };
}

function buttons(container: HTMLElement) {
  return [...container.querySelectorAll("button")];
}

describe("DocumentSelectionBar", () => {
  beforeEach(() => {
    mocks.writeText.mockClear();
    useAppStore.setState({
      composerDocRefs: {},
      documentPaneWorkspaceId: WS,
      workspaces: [workspace(null)],
      selectedSessionIdByWorkspaceId: { [WS]: SESSION },
    });
  });
  afterEach(cleanupUi);

  it("offers Ask about this and Copy, and Ask adds a quoted pill", async () => {
    const dismiss = vi.fn();
    const { container } = await renderUi(
      <DocumentSelectionBar
        selection={{ documentId: DOC, version: 3, quote: "840 ms" }}
        shown={shown}
        dismiss={dismiss}
      />,
    );
    expect(buttons(container).map((b) => b.textContent)).toEqual(["Ask about this", "Copy"]);
    await act(async () => buttons(container)[0]!.click());
    expect(useAppStore.getState().composerDocRefs[SESSION]).toMatchObject([
      { documentId: DOC, version: 3, title: "Plan", quote: "840 ms" },
    ]);
    expect(dismiss).toHaveBeenCalled();
  });

  it("copies the validated selection", async () => {
    const { container } = await renderUi(
      <DocumentSelectionBar
        selection={{ documentId: DOC, version: 3, quote: "<b>840</b> ms" }}
        shown={shown}
        dismiss={() => {}}
      />,
    );
    await act(async () => buttons(container)[1]!.click());
    expect(mocks.writeText).toHaveBeenCalledWith("<b>840</b> ms");
  });

  it("shows nothing for a selection from another version or document", async () => {
    const { container, rerender } = await renderUi(
      <DocumentSelectionBar
        selection={{ documentId: DOC, version: 2, quote: "stale" }}
        shown={shown}
        dismiss={() => {}}
      />,
    );
    expect(container.innerHTML).toBe("");
    await rerender(
      <DocumentSelectionBar
        selection={{ documentId: "11111111-2222-4333-8444-555555555555", version: 3, quote: "x" }}
        shown={shown}
        dismiss={() => {}}
      />,
    );
    expect(container.innerHTML).toBe("");
  });

  it("offers only Copy in a remote workspace", async () => {
    useAppStore.setState({ workspaces: [workspace("conn-1")] });
    const { container } = await renderUi(
      <DocumentSelectionBar
        selection={{ documentId: DOC, version: 3, quote: "q" }}
        shown={shown}
        dismiss={() => {}}
      />,
    );
    expect(buttons(container).map((b) => b.textContent)).toEqual(["Copy"]);
  });
});
