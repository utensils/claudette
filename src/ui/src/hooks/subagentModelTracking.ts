import type { StreamEvent } from "../types/agent-events";
import type { ToolActivity } from "../stores/useAppStore";
import { parseToolInput, nonEmptyStringField } from "../utils/toolInput";
import {
  isSubagentModelSource,
  refineSubagentModel,
  type SubagentModelSource,
} from "../utils/subagentModel";
import {
  resolveSubagentModel,
  type ResolvedSubagentModel,
} from "../services/tauri/subagentModel";
import { useAppStore } from "../stores/useAppStore";
import { findToolActivity } from "../stores/findToolActivity";

/**
 * Model attribution for Claude subagents, fed from the agent stream.
 *
 * Three observations meet here:
 * - the backend's resolution of the requested model (Agent tool input, agent
 *   definition, parent), asked for once when the subagent starts;
 * - the concrete model id on the subagent's own `assistant` messages;
 * - the context window per model from the turn `result`'s `modelUsage`.
 *
 * The result lands on the Agent activity (`agentModel`,
 * `agentModelSource`, `agentContextWindow`) and is persisted with it, so a
 * replayed turn shows what the live one did. Kept out of `useAgentStream`
 * so that hook only forwards events.
 */
export interface SubagentModelOps {
  getActivity: (sessionId: string, toolUseId: string) => ToolActivity | undefined;
  update: (sessionId: string, toolUseId: string, updates: Partial<ToolActivity>) => void;
  /** Write the activity's late fields onto its saved row, if it has one. */
  persist: (sessionId: string, toolUseId: string) => void;
  /** The model the session was started with (`selectedModel`), if any. */
  sessionModel: (sessionId: string) => string | null;
  /** Agent activities of a session, live and completed. */
  agentActivities: (sessionId: string) => readonly ToolActivity[];
  resolve: (args: {
    chatSessionId: string;
    subagentType: string | null;
    inputModel: string | null;
    parentModel: string | null;
  }) => Promise<ResolvedSubagentModel | null>;
}

/** Minimum gap between `stream_event` heartbeats so token deltas don't
 *  churn the store while still keeping silence detection accurate. */
const STREAM_HEARTBEAT_INTERVAL_MS = 2_000;

interface Tracked {
  resolved: { model: string; source: SubagentModelSource } | null;
  /** Resolution has been requested (or already populated from replay). */
  started: boolean;
  /** Resolution asked for and not yet answered. */
  pending: boolean;
  observed: string | null;
  /** Epoch ms of the last heartbeat written to `agentLastEventAt`. */
  lastHeartbeatMs: number;
}

export class SubagentModelTracker {
  private readonly mainModel = new Map<string, string>();
  private readonly windows = new Map<string, Map<string, number>>();
  private readonly tracked = new Map<string, Tracked>();

  private readonly ops: SubagentModelOps;

  constructor(ops: SubagentModelOps) {
    this.ops = ops;
  }

  /** Feed every stream event, before any early return for subagent events. */
  observe(sessionId: string, event: StreamEvent, now: () => string = () => new Date().toISOString()): void {
    if (event.type === "assistant") {
      const model = event.message.model;
      const parent = event.parent_tool_use_id;
      if (!parent) {
        if (model) this.mainModel.set(sessionId, model);
        return;
      }
      this.onSubagentMessage(sessionId, parent, model ?? null, now());
      return;
    }
    if (event.type === "stream_event" && event.parent_tool_use_id) {
      this.onSubagentHeartbeat(sessionId, event.parent_tool_use_id, now());
      return;
    }
    if (event.type === "system" && event.subtype === "task_started" && event.tool_use_id) {
      this.start(sessionId, event.tool_use_id);
      return;
    }
    if (event.type === "result" && event.modelUsage) {
      const windows = this.windows.get(sessionId) ?? new Map<string, number>();
      for (const [model, usage] of Object.entries(event.modelUsage)) {
        if (typeof usage?.contextWindow === "number" && usage.contextWindow > 0) {
          windows.set(model, usage.contextWindow);
        }
      }
      this.windows.set(sessionId, windows);
      this.backfillWindows(sessionId);
    }
  }

  /** Forget a session's observations (process exit, session closed). */
  reset(sessionId: string): void {
    this.mainModel.delete(sessionId);
    this.windows.delete(sessionId);
    for (const key of [...this.tracked.keys()]) {
      if (key.startsWith(`${sessionId}\u0000`)) this.tracked.delete(key);
    }
  }

  private key(sessionId: string, toolUseId: string): string {
    return `${sessionId}\u0000${toolUseId}`;
  }

  private entry(sessionId: string, toolUseId: string): Tracked {
    const key = this.key(sessionId, toolUseId);
    let entry = this.tracked.get(key);
    if (!entry) {
      const activity = this.ops.getActivity(sessionId, toolUseId);
      // A replayed or already-attributed activity keeps what it has.
      const source = activity?.agentModelSource;
      const hasResolved = !!(activity?.agentModel && isSubagentModelSource(source));
      entry = {
        resolved: hasResolved ? { model: activity.agentModel!, source } : null,
        started: hasResolved,
        pending: false,
        observed: null,
        lastHeartbeatMs: 0,
      };
      this.tracked.set(key, entry);
    }
    return entry;
  }

  private start(sessionId: string, toolUseId: string): void {
    const activity = this.ops.getActivity(sessionId, toolUseId);
    if (!activity || (activity.toolName !== "Agent" && activity.toolName !== "Task")) return;
    const entry = this.entry(sessionId, toolUseId);
    if (entry.started || entry.pending || entry.resolved) return;
    entry.started = true;
    entry.pending = true;
    const input = parseToolInput(activity.inputJson);
    void this.ops
      .resolve({
        chatSessionId: sessionId,
        subagentType: nonEmptyStringField(input?.subagent_type) ?? null,
        inputModel: nonEmptyStringField(input?.model) ?? null,
        parentModel: this.mainModel.get(sessionId) ?? this.ops.sessionModel(sessionId),
      })
      .then((resolved) => {
        entry.resolved = resolved;
      })
      .catch(() => {
        // Without the backend (or for a remote session it can't see), the
        // subagent's own messages still name the model it ran on.
        entry.resolved = null;
      })
      .finally(() => {
        entry.pending = false;
        this.apply(sessionId, toolUseId, null);
      });
  }

  private onSubagentMessage(sessionId: string, toolUseId: string, model: string | null, at: string): void {
    const activity = this.ops.getActivity(sessionId, toolUseId);
    if (!activity) return;
    const entry = this.entry(sessionId, toolUseId);
    if (model) entry.observed = model;
    const parsedAt = Date.parse(at);
    if (Number.isFinite(parsedAt)) entry.lastHeartbeatMs = parsedAt;
    // If the subagent's first message arrives before (or without)
    // `task_started`, kick off resolution now so explicit `input.model` /
    // agent definitions are not misattributed as inherited.
    if (!entry.started && !entry.pending && !entry.resolved) {
      this.start(sessionId, toolUseId);
    }
    this.apply(sessionId, toolUseId, at);
  }

  private onSubagentHeartbeat(sessionId: string, toolUseId: string, at: string): void {
    const activity = this.ops.getActivity(sessionId, toolUseId);
    if (!activity) return;
    const entry = this.entry(sessionId, toolUseId);
    const parsedAt = Date.parse(at);
    if (Number.isFinite(parsedAt)) {
      if (parsedAt - entry.lastHeartbeatMs < STREAM_HEARTBEAT_INTERVAL_MS) return;
      entry.lastHeartbeatMs = parsedAt;
    }
    this.ops.update(sessionId, toolUseId, { agentLastEventAt: at });
  }

  /** Write the current attribution (and the event time, when given). */
  private apply(sessionId: string, toolUseId: string, at: string | null): void {
    const activity = this.ops.getActivity(sessionId, toolUseId);
    if (!activity) return;
    const entry = this.entry(sessionId, toolUseId);
    const updates: Partial<ToolActivity> = {};
    if (at) updates.agentLastEventAt = at;
    // While the backend is still answering, hold the observed model back:
    // the source can't be told yet, and a chip that flips is worse than one
    // that appears a moment later.
    const refined = entry.pending
      ? null
      : refineSubagentModel(entry.resolved, entry.observed, this.mainModel.get(sessionId) ?? null);
    let attributionChanged = false;
    if (refined) {
      const window = this.windows.get(sessionId)?.get(refined.model) ?? null;
      if (activity.agentModel !== refined.model || activity.agentModelSource !== refined.source) {
        updates.agentModel = refined.model;
        updates.agentModelSource = refined.source;
        attributionChanged = true;
      }
      if (window && activity.agentContextWindow !== window) {
        updates.agentContextWindow = window;
        attributionChanged = true;
      }
    }
    if (Object.keys(updates).length === 0) return;
    this.ops.update(sessionId, toolUseId, updates);
    if (attributionChanged) this.ops.persist(sessionId, toolUseId);
  }

  private backfillWindows(sessionId: string): void {
    const windows = this.windows.get(sessionId);
    if (!windows) return;
    for (const activity of this.ops.agentActivities(sessionId)) {
      const window = activity.agentModel ? windows.get(activity.agentModel) : undefined;
      if (window && activity.agentContextWindow !== window) {
        this.ops.update(sessionId, activity.toolUseId, { agentContextWindow: window });
        this.ops.persist(sessionId, activity.toolUseId);
      }
    }
  }
}

/** A tracker bound to the app store and the Tauri backend. */
export function createStoreSubagentModelTracker(
  persist: (sessionId: string, toolUseId: string) => void,
): SubagentModelTracker {
  return new SubagentModelTracker({
    getActivity: (sessionId, toolUseId) =>
      findToolActivity(useAppStore.getState(), sessionId, toolUseId),
    update: (sessionId, toolUseId, updates) =>
      useAppStore.getState().updateToolActivity(sessionId, toolUseId, updates),
    persist,
    sessionModel: (sessionId) => useAppStore.getState().selectedModel[sessionId] ?? null,
    agentActivities: (sessionId) => {
      const state = useAppStore.getState();
      const all = [
        ...(state.completedTurns[sessionId] ?? []).flatMap((turn) => turn.activities),
        ...(state.toolActivities[sessionId] ?? []),
      ];
      return all.filter((a) => a.toolName === "Agent" || a.toolName === "Task");
    },
    resolve: resolveSubagentModel,
  });
}
