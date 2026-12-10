// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ChatSession } from "../../../types";

// A fake backend: chat rows by id, as the Tauri commands would answer.
const db = new Map<string, ChatSession>();
const calls: string[] = [];
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, args: Record<string, unknown> = {}) => {
    calls.push(cmd);
    switch (cmd) {
      case "get_chat_session": {
        const row = db.get(args.sessionId as string);
        return row ? Promise.resolve({ ...row }) : Promise.reject("chat session not found");
      }
      case "restore_chat_session": {
        const row = db.get(args.sessionId as string)!;
        const restored: ChatSession = { ...row, status: "Active", archived_at: null };
        db.set(row.id, restored);
        return Promise.resolve({ ...restored });
      }
      case "list_chat_sessions":
        return Promise.resolve(
          [...db.values()]
            .filter((s) => s.workspace_id === args.workspaceId && (args.includeArchived || s.status === "Active"))
            .map((s) => ({ ...s })),
        );
      default:
        return Promise.resolve(null);
    }
  }),
}));

import { useAppStore } from "../../../stores/useAppStore";
import { useSessionTabActions } from "../../chat/useSessionTabActions";
import { actUi, cleanupUi, renderUi } from "../../ui/test-render";
import { openDetailChat } from "./openDetailChat";

function chat(id: string, over: Partial<ChatSession> = {}): ChatSession {
  return {
    id,
    workspace_id: "w1",
    session_id: null,
    name: id,
    name_edited: false,
    turn_count: 1,
    sort_order: 0,
    status: "Active",
    created_at: "2026-12-01T12:00:00Z",
    archived_at: null,
    cli_invocation: null,
    agent_status: "Idle",
    needs_attention: false,
    attention_kind: null,
    ...over,
  };
}

/** The workspace chat surface's session loader (what SessionTabs mounts),
 *  run for whichever workspace is selected. */
function Loader({ workspaceId }: { workspaceId: string }) {
  useSessionTabActions({
    workspaceId,
    activeSessions: [],
    activeSessionById: new Map(),
    diffTabs: [],
    fileTabs: [],
    selectedSessionId: null,
    switchToSession: () => {},
    requestCloseFileTabsBatch: () => true,
  });
  return null;
}
function ChatSurface() {
  const ws = useAppStore((s) => s.selectedWorkspaceId);
  return ws ? <Loader key={ws} workspaceId={ws} /> : null;
}

const settle = () => actUi(() => undefined);
const selected = () => useAppStore.getState().selectedSessionIdByWorkspaceId.w1;

beforeEach(() => {
  db.clear();
  calls.length = 0;
  db.set("c-other", chat("c-other", { sort_order: 0 }));
  db.set("c-target", chat("c-target", { sort_order: 1, status: "Archived", archived_at: "2026-12-02T12:00:00Z" }));
  useAppStore.setState({
    selectedWorkspaceId: null,
    sessionsByWorkspace: {},
    selectedSessionIdByWorkspaceId: {},
    sessionsLoadedByWorkspace: {},
  });
});

afterEach(cleanupUi);

describe("openDetailChat", () => {
  it("restores an archived chat, then opens it through the workspace's own session load", async () => {
    await renderUi(<ChatSurface />);
    let opened = false;
    await actUi(() => {
      void openDetailChat("w1", "c-target").then((ok) => (opened = ok));
    });
    await settle();
    await settle();
    expect(opened).toBe(true);
    expect(calls).toContain("restore_chat_session");
    expect(useAppStore.getState().selectedWorkspaceId).toBe("w1");
    // The chat surface's list load ran after the restore: the chat is
    // listed as active and stays selected, rather than another chat.
    expect(calls.indexOf("list_chat_sessions")).toBeGreaterThan(calls.indexOf("restore_chat_session"));
    const listed = useAppStore.getState().sessionsByWorkspace.w1 ?? [];
    expect(listed.find((s) => s.id === "c-target")?.status).toBe("Active");
    expect(selected()).toBe("c-target");
  });

  it("swaps in the restored row when the workspace's list is already loaded", async () => {
    useAppStore.setState({ selectedWorkspaceId: "w1" });
    await renderUi(<ChatSurface />);
    await settle();
    expect(selected()).toBe("c-other");
    // Seeded with the archived row as some views keep it.
    useAppStore.getState().addChatSession({ ...db.get("c-target")! });
    await actUi(() => void openDetailChat("w1", "c-target"));
    await settle();
    const rows = useAppStore.getState().sessionsByWorkspace.w1.filter((s) => s.id === "c-target");
    expect(rows).toHaveLength(1);
    expect(rows[0].status).toBe("Active");
    expect(selected()).toBe("c-target");
  });

  it("opens an active chat without restoring it", async () => {
    db.set("c-target", chat("c-target", { sort_order: 1 }));
    await renderUi(<ChatSurface />);
    await actUi(() => void openDetailChat("w1", "c-target"));
    await settle();
    await settle();
    expect(calls).not.toContain("restore_chat_session");
    expect(selected()).toBe("c-target");
  });

  it("selects only the workspace when the chat can't be found", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    await renderUi(<ChatSurface />);
    let opened = true;
    await actUi(() => {
      void openDetailChat("w1", "missing").then((ok) => (opened = ok));
    });
    await settle();
    await settle();
    expect(opened).toBe(false);
    expect(useAppStore.getState().selectedWorkspaceId).toBe("w1");
    expect(selected()).not.toBe("missing");
    error.mockRestore();
  });
});
