// @vitest-environment happy-dom

// Reopening a chat: cards are rebuilt from persisted checkpoint rows alone,
// through the same reconstruct path the app uses, with no live events.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import type { ChatMessage } from "../../../types/chat";
import type { CompletedTurnData, TurnToolActivityData } from "../../../types/checkpoint";
import { reconstructCompletedTurns } from "../../../utils/reconstructTurns";
import { cleanupUi, renderUi } from "../../ui/test-render";
import { MessagesWithTurns } from "../MessagesWithTurns";
import { resetDocumentLookups } from "./useDocumentRecord";
import {
  DOC_ID,
  HARNESSES,
  conflictBody,
  createInput,
  createdBody,
  editInput,
  editedBody,
  recordedActivities,
  toolName,
  wrapResult,
  type Harness,
} from "./docToolShapes.test-util";
import "../../../i18n";

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(() => Promise.resolve()),
  getDocument: vi.fn(),
  listWorkspaceFiles: vi.fn(() => Promise.resolve([])),
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => {})) }));
vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});

const WORKSPACE_ID = "workspace-1";
const SESSION_ID = "session-1";

function message(id: string, role: ChatMessage["role"], content: string): ChatMessage {
  return {
    id,
    workspace_id: WORKSPACE_ID,
    chat_session_id: SESSION_ID,
    role,
    content,
    cost_usd: null,
    duration_ms: null,
    created_at: "2026-12-09T00:00:00.000Z",
    thinking: null,
    input_tokens: null,
    output_tokens: null,
    cache_read_tokens: null,
    cache_creation_tokens: null,
  };
}

function row(
  harness: Harness,
  order: number,
  tool: string,
  input: string,
  result: string,
  legacyAcp = false,
): TurnToolActivityData {
  return {
    id: `row-${harness}-${order}`,
    checkpoint_id: `cp-${harness}`,
    tool_use_id: `tu-${harness}-${order}`,
    tool_name: toolName(harness, tool, legacyAcp),
    input_json: input,
    result_text: result,
    summary: "",
    sort_order: order,
    assistant_message_ordinal: 0,
    agent_task_id: null,
    agent_description: null,
    agent_last_tool_name: null,
    agent_tool_use_count: null,
    agent_status: null,
    agent_tool_calls_json: "[]",
    agent_thinking_blocks_json: "[]",
    agent_result_text: null,
    workflow_progress_json: "[]",
  };
}

beforeEach(() => {
  resetDocumentLookups();
  mocks.getDocument.mockReset();
  mocks.getDocument.mockResolvedValue({ id: DOC_ID, title: "Checkout got slower in 2.4" });
  useAppStore.setState({
    workspaces: [
      {
        id: WORKSPACE_ID,
        repository_id: "repo-1",
        name: "Workspace",
        worktree_path: "/repo",
        branch_name: "main",
        status: "Active",
        status_line: "",
        created_at: "2026-12-09T00:00:00.000Z",
        sort_order: 0,
        input_values: null,
        remote_connection_id: null,
        agent_status: "Idle",
      },
    ],
    chatMessages: {},
    chatAttachments: {},
    chatPagination: {},
    completedTurns: {},
    toolActivities: {},
    collapsedToolGroupsBySession: {},
    checkpoints: {},
    claudeAuthFailure: null,
    resolvedClaudeAuthFailureMessageId: null,
    diffFiles: [],
    diffMergeBase: "base-sha",
    fileTabsByWorkspace: {},
    activeFileTabByWorkspace: {},
    openDocument: null,
    selectedWorkspaceId: WORKSPACE_ID,
    documentPane: null,
  });
});

afterEach(async () => {
  await cleanupUi();
});

describe("document cards on reopen", () => {
  it("opens a document address pasted in a user message without a tool card", async () => {
    const url = `claudette-doc://${DOC_ID}/v3`;
    const { container } = await renderUi(
      <MessagesWithTurns
        messages={[message("user-1", "User", `Check ${url}.`)]}
        workspaceId={WORKSPACE_ID}
        sessionId={SESSION_ID}
        isRunning={false}
        searchQuery=""
        toolDisplayMode="grouped"
      />,
    );
    const link = container.querySelector<HTMLButtonElement>('[role="link"]');
    expect(link?.textContent).toBe(url);
    expect(link?.hasAttribute("href")).toBe(false);
    await act(async () => link?.click());
    expect(useAppStore.getState().documentPane).toEqual({ documentId: DOC_ID, version: 3, compareTo: null });
  });

  for (const harness of HARNESSES) {
    it(`rebuilds every card state from persisted ${harness} rows`, async () => {
      const messages = [message("user-1", "User", "Write it up"), message("assistant-1", "Assistant", "Done.")];
      const turn: CompletedTurnData = {
        checkpoint_id: `cp-${harness}`,
        message_id: "assistant-1",
        turn_index: 0,
        message_count: 2,
        commit_hash: null,
        activities: [
          row(harness, 0, "doc_create", createInput(), wrapResult(harness, [createdBody()]), harness === "antigravity"),
          row(harness, 1, "doc_edit", editInput(1), wrapResult(harness, [editedBody()])),
          row(harness, 2, "doc_edit", editInput(1), wrapResult(harness, [conflictBody(1, 2)], true)),
          row(harness, 3, "doc_edit", editInput(2), wrapResult(harness, [editedBody({ version: 3 })])),
          // No result stored (a stopped turn, or ACP's empty result): the
          // ordinary row, not a card.
          row(harness, 4, "doc_replace", JSON.stringify({ id: DOC_ID, base_version: 3, html: "<p>x</p>", change_summary: "s" }), ""),
          // Codex's status-only result: the ordinary row too.
          row(harness, 5, "doc_create", createInput(), JSON.stringify({ status: "completed" })),
        ],
      };
      useAppStore.setState({
        completedTurns: { [SESSION_ID]: reconstructCompletedTurns(messages, [turn]) },
      });

      const { container } = await renderUi(
        <MessagesWithTurns
          messages={messages}
          workspaceId={WORKSPACE_ID}
          sessionId={SESSION_ID}
          isRunning={false}
          searchQuery=""
          toolDisplayMode="grouped"
        />,
      );
      await act(async () => {
        await Promise.resolve();
      });

      const states = [...container.querySelectorAll('[data-testid="document-card"]')].map((card) =>
        card.getAttribute("data-state"),
      );
      expect(states).toEqual(["published", "revision", "conflict", "revision"]);
      expect(container.textContent).toContain("doc_replace");
      expect(container.textContent).toContain("Compare v2 → v3");
      expect(container.querySelector("iframe")).toBeNull();
      // Nothing is "writing", and nothing offers to stop a turn that ended.
      expect(container.textContent).not.toContain("Writing a document");
      expect([...container.querySelectorAll("button")].some((b) => b.textContent === "Stop")).toBe(false);
    });
  }
});

// Real recordings (see docToolShapes.test-util.ts): each must give a card or,
// for a shape that is not the documented one, the ordinary row, never throw.
const recorded = recordedActivities();
// Registered only once a recording exists: vitest refuses an empty suite.
if (recorded.length > 0) describe("recorded harness calls", () => {
  for (const { call, activity } of recorded) {
    it(`renders ${call.harness} ${call.label}`, async () => {
      useAppStore.setState({
        toolActivities: {},
        completedTurns: {
          [SESSION_ID]: [
            { id: "recorded", activities: [activity], messageCount: 2, collapsed: false, afterMessageIndex: 2 },
          ],
        },
      });
      const { container } = await renderUi(
        <MessagesWithTurns
          messages={[message("user-1", "User", "x"), message("assistant-1", "Assistant", "y")]}
          workspaceId={WORKSPACE_ID}
          sessionId={SESSION_ID}
          isRunning={false}
          searchQuery=""
          toolDisplayMode="grouped"
        />,
      );
      const card = container.querySelector('[data-testid="document-card"]');
      expect(card !== null || container.textContent?.includes("claudette")).toBe(true);
    });
  }
});
