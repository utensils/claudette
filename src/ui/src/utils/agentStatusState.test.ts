import { describe, expect, it } from "vitest";
import type { AgentStatus, Workspace } from "../types/workspace";
import type { ChatSession } from "../types/chat";
import { agentStatusState, agentStatusStateFromKind } from "./agentStatusState";

function makeWorkspace(agent_status: AgentStatus): Workspace {
  return {
    id: "ws-1",
    repository_id: "repo-1",
    name: "ws",
    branch_name: "feat/x",
    worktree_path: null,
    status: "Active",
    agent_status,
    status_line: "",
    created_at: "2026-01-01T00:00:00Z",
    sort_order: 0,
    input_values: null,
    remote_connection_id: null,
  };
}

function makeSession(over: Partial<ChatSession> = {}): ChatSession {
  return {
    id: "s-1",
    workspace_id: "ws-1",
    session_id: null,
    name: "Main",
    name_edited: false,
    turn_count: 0,
    sort_order: 0,
    status: "Active",
    created_at: "2026-01-01T00:00:00Z",
    archived_at: null,
    cli_invocation: null,
    agent_status: "Idle",
    needs_attention: false,
    attention_kind: null,
    ...over,
  };
}

describe("agentStatusState", () => {
  it("maps each workspace agent_status variant", () => {
    const cases: [AgentStatus, string][] = [
      ["Running", "running"],
      ["Compacting", "running"],
      ["Idle", "idle"],
      ["IdleWithBackground", "idle"],
      ["Stopped", "stopped"],
      [{ Error: "boom" }, "stopped"],
    ];
    for (const [status, expected] of cases) {
      const ws = makeWorkspace(status);
      expect(agentStatusState({ agentStatus: ws.agent_status })).toBe(expected);
    }
  });

  it("shows a sleeping workspace as sleeping over idle, stopped and unread", () => {
    expect(agentStatusState({ agentStatus: "Idle", sleeping: true })).toBe("sleeping");
    expect(agentStatusState({ agentStatus: "Stopped", sleeping: true })).toBe("sleeping");
    expect(agentStatusState({ agentStatus: "Idle", unreadCompletion: true, sleeping: true })).toBe(
      "sleeping",
    );
  });

  it("never hides a busy agent or a question behind sleep", () => {
    expect(agentStatusState({ agentStatus: "Running", sleeping: true })).toBe("running");
    expect(
      agentStatusState({ agentStatus: "Idle", needsAttention: true, attentionKind: "Ask", sleeping: true }),
    ).toBe("needs-you");
  });

  describe("waiting (an upcoming scheduled run)", () => {
    const nextRunAt = "2026-12-18T09:00:00Z";

    it("replaces idle, including with background work or a missing status", () => {
      expect(agentStatusState({ agentStatus: "Idle", nextRunAt })).toBe("waiting");
      expect(agentStatusState({ agentStatus: "IdleWithBackground", nextRunAt })).toBe("waiting");
      expect(agentStatusState({ agentStatus: null, nextRunAt })).toBe("waiting");
    });

    it("stays idle with no next run", () => {
      expect(agentStatusState({ agentStatus: "Idle", nextRunAt: null })).toBe("idle");
      expect(agentStatusState({ agentStatus: "Idle", nextRunAt: undefined })).toBe("idle");
    });

    it("loses to needs-you and plan", () => {
      expect(
        agentStatusState({ agentStatus: "Idle", needsAttention: true, attentionKind: "Ask", nextRunAt }),
      ).toBe("needs-you");
      expect(
        agentStatusState({ agentStatus: "Idle", needsAttention: true, attentionKind: "Plan", nextRunAt }),
      ).toBe("plan");
    });

    it("loses to done and running", () => {
      expect(agentStatusState({ agentStatus: "Idle", unreadCompletion: true, nextRunAt })).toBe("done");
      expect(agentStatusState({ agentStatus: "Running", nextRunAt })).toBe("running");
      expect(agentStatusState({ agentStatus: "Compacting", nextRunAt })).toBe("running");
      expect(agentStatusState({ agentStatus: "Idle", backgroundAgents: true, nextRunAt })).toBe("running");
    });

    it("loses to stopped", () => {
      expect(agentStatusState({ agentStatus: "Stopped", nextRunAt })).toBe("stopped");
      expect(agentStatusState({ agentStatus: { Error: "boom" }, nextRunAt })).toBe("stopped");
    });

    it("keeps a sleeping workspace with a schedule sleeping", () => {
      expect(agentStatusState({ agentStatus: "Idle", sleeping: true, nextRunAt })).toBe("sleeping");
    });
  });

  it("treats a missing status as idle", () => {
    expect(agentStatusState({ agentStatus: null })).toBe("idle");
    expect(agentStatusState({ agentStatus: undefined })).toBe("idle");
  });

  it("puts attention first: Ask is needs-you, Plan is plan, even while running", () => {
    const ask = makeSession({ agent_status: "Running", needs_attention: true, attention_kind: "Ask" });
    const plan = makeSession({ needs_attention: true, attention_kind: "Plan" });
    const unknownKind = makeSession({ needs_attention: true, attention_kind: null });
    const toInput = (s: ChatSession) => ({
      agentStatus: s.agent_status,
      needsAttention: s.needs_attention,
      attentionKind: s.attention_kind,
      unreadCompletion: true,
    });
    expect(agentStatusState(toInput(ask))).toBe("needs-you");
    expect(agentStatusState(toInput(plan))).toBe("plan");
    expect(agentStatusState(toInput(unknownKind))).toBe("needs-you");
  });

  it("shows an unread completion as done only while the agent is not busy", () => {
    expect(agentStatusState({ agentStatus: "Idle", unreadCompletion: true })).toBe("done");
    expect(agentStatusState({ agentStatus: "Stopped", unreadCompletion: true })).toBe("done");
    expect(agentStatusState({ agentStatus: "Running", unreadCompletion: true })).toBe("running");
    expect(agentStatusState({ agentStatus: "Compacting", unreadCompletion: true })).toBe("running");
  });

  it("ignores attentionKind when nothing needs attention", () => {
    const s = makeSession({ agent_status: "Running", needs_attention: false, attention_kind: "Plan" });
    expect(
      agentStatusState({
        agentStatus: s.agent_status,
        needsAttention: s.needs_attention,
        attentionKind: s.attention_kind,
      }),
    ).toBe("running");
  });
});

describe("agentStatusState — background agents", () => {
  it("reads as running while background agents work, over an idle parent", () => {
    expect(agentStatusState({ agentStatus: "Idle", backgroundAgents: true })).toBe("running");
    expect(agentStatusState({ agentStatus: "IdleWithBackground", backgroundAgents: true })).toBe("running");
  });

  it("keeps background Bash alone reading as idle", () => {
    expect(agentStatusState({ agentStatus: "IdleWithBackground" })).toBe("idle");
  });

  it("holds the unread completion until the background agents finish", () => {
    expect(
      agentStatusState({ agentStatus: "Idle", unreadCompletion: true, backgroundAgents: true }),
    ).toBe("running");
    expect(agentStatusState({ agentStatus: "Idle", unreadCompletion: true })).toBe("done");
  });

  it("still lets a question outrank them", () => {
    expect(
      agentStatusState({
        agentStatus: "Idle",
        backgroundAgents: true,
        needsAttention: true,
        attentionKind: "Ask",
      }),
    ).toBe("needs-you");
  });
});

describe("agentStatusStateFromKind", () => {
  it("maps SessionStatusIcon kinds to glyph states", () => {
    expect(agentStatusStateFromKind("running")).toBe("running");
    expect(agentStatusStateFromKind("ask")).toBe("needs-you");
    expect(agentStatusStateFromKind("plan")).toBe("plan");
    expect(agentStatusStateFromKind("unread")).toBe("done");
    expect(agentStatusStateFromKind("stopped")).toBe("stopped");
    expect(agentStatusStateFromKind("idle")).toBe("idle");
  });
});
