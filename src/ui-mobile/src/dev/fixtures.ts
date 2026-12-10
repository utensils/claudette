import { MockHost, wirePermission, wirePlan, wireQuestion, wireRunning, type HostProfile } from "../client/mockHost";

// Canned data for the mock host: screen work in a browser (`?mock=desktop`),
// screenshots, and the screens' tests. Names and numbers are made up.

export const PLAN_TEXT = `Switch order history from offset to keyset pagination, so page 40 is as fast as page 1.

1. Add a cursor type
   \`OrderCursor { created_at, id }\` in \`src/orders/cursor.rs\`
2. Change the orders query
   Keyset on (created_at, id), page size 25
3. Update the API
   \`?after=\` replaces \`?page=\`; the old param still works for a release
4. Infinite scroll in OrderHistory
5. Index migration
   \`CREATE INDEX CONCURRENTLY\` in \`migrations/0042_orders.sql\`
6. Tests
   Cursor round-trip, empty page, ties on created_at`;

export const QUESTIONS = [
  {
    question: "Where should card fingerprints live?",
    header: "Storage",
    options: [
      { label: "Provider vault metadata", description: "No new table. Lookups go through the API, about 120 ms each." },
      { label: "Our own table", description: "Fast duplicate checks. Needs a migration and a retention rule." },
    ],
    multiSelect: false,
  },
  {
    question: "Which retention rule applies?",
    header: "Retention",
    options: [
      { label: "30 days", description: "Matches the audit log." },
      { label: "Until the card is removed", description: null },
    ],
    multiSelect: false,
  },
];

export const INBOX = {
  needs_you: [
    wireQuestion({
      workspace_id: "ws-1",
      workspace_name: "Saved payment methods",
      repository_name: "seed-shop",
      chat_session_id: "chat-1",
      tool_use_id: "tool-q",
      waiting_since: Date.now() - 2 * 60_000,
      questions: QUESTIONS.map((q) => ({
        question: q.question,
        header: q.header,
        options: q.options,
        multi_select: q.multiSelect,
      })),
    }),
    wirePlan({
      workspace_id: "ws-1",
      workspace_name: "Order history pagination",
      repository_name: "seed-shop",
      chat_session_id: "chat-2",
      tool_use_id: "tool-p",
      step_count: 6,
      waiting_since: Date.now() - 5 * 60_000,
    }),
    wirePermission({
      workspace_id: "ws-2",
      workspace_name: "Rich data blocks",
      repository_name: "claudette",
      chat_session_id: "chat-3",
      tool_use_id: "tool-x",
      tool_name: "Bash",
      target: "git push",
      waiting_since: Date.now() - 4 * 60_000,
    }),
  ],
  running: [
    wireRunning({
      workspace_name: "Webhook signature check",
      chat_session_name: "Webhook signature check",
      chat_session_id: "chat-9",
      latest_tool: { name: "Edit", target: "src/webhooks/verify.rs" },
      started_at: Date.now() - 11 * 60_000,
    }),
    wireRunning({
      workspace_name: "Address autocomplete",
      chat_session_name: "Address autocomplete",
      chat_session_id: "chat-10",
      latest_tool: { name: "Bash", target: "npm test -- address" },
      started_at: Date.now() - 7 * 60_000,
    }),
  ],
};

const SESSION = { id: "chat-1", workspace_id: "ws-1", name: "Saved payment methods", archived: false, created_at: "2026-12-09T09:00:00Z" };

function message(id: string, role: string, content: string) {
  return { id, workspace_id: "ws-1", chat_session_id: "chat-1", role, content, created_at: "2026-12-09T09:00:00Z" };
}

function activity(id: string, name: string, input: Record<string, unknown>, extra: Record<string, unknown> = {}) {
  return {
    id: `a-${id}`,
    checkpoint_id: "cp-1",
    tool_use_id: id,
    tool_name: name,
    input_json: JSON.stringify(input),
    result_text: "",
    summary: "",
    sort_order: 0,
    assistant_message_ordinal: 0,
    ...extra,
  };
}

/** A chat with a persisted turn (tool lines, two subagents) and a question waiting. */
export function chatSnapshot(overrides: Record<string, unknown> = {}) {
  return {
    session: { ...SESSION, agent_status: "Idle" },
    messages: [
      message("m1", "User", "Where should we keep card fingerprints?"),
      message("m2", "Assistant", "The provider returns a fingerprint per card. I can keep it in their vault metadata or add a card_fingerprints table."),
    ],
    attachments: [],
    completed_turns: [
      {
        checkpoint_id: "cp-1",
        message_id: "m2",
        turn_index: 0,
        message_count: 2,
        commit_hash: null,
        activities: [
          activity("t1", "Grep", { pattern: "fingerprint", path: "src/" }),
          activity("t2", "Read", { file_path: "src/payments/vault.rs" }),
          activity("t3", "Edit", { file_path: "src/payments/vault.rs" }),
          activity("t4", "Agent", { description: "Explore" }, { agent_description: "Explore", agent_status: "running", agent_model: "claude-sonnet-5-5", agent_last_tool_name: "Read" }),
          activity("t5", "Agent", { description: "Review" }, { agent_description: "Review", agent_status: "completed", agent_model: "claude-sonnet-5-5" }),
        ],
      },
    ],
    pending_controls: [
      {
        tool_use_id: "tool-q",
        tool_name: "AskUserQuestion",
        kind: "ask_user_question",
        input: { questions: QUESTIONS },
      },
    ],
    has_more: false,
    total_count: 2,
    ...overrides,
  };
}

export function planSnapshot() {
  return {
    ...chatSnapshot(),
    session: { ...SESSION, id: "chat-2", name: "Order history pagination", agent_status: "Idle" },
    pending_controls: [{ tool_use_id: "tool-p", tool_name: "ExitPlanMode", kind: "exit_plan_mode", input: { plan: PLAN_TEXT } }],
  };
}

export interface FixtureOptions {
  profile?: HostProfile;
  /** Start with nothing waiting. */
  empty?: boolean;
  /** The phone's role on the host. */
  role?: string;
}

/** A mock host with the fixtures above, connected as `saved-1`. */
export function fixtureHost(options: FixtureOptions = {}): MockHost {
  const host = new MockHost({ profile: options.profile ?? "desktop", role: options.role });
  host.setInbox(options.empty ? { needs_you: [], running: [] } : INBOX);
  host.reply("get_chat_snapshot", (p) =>
    p.chat_session_id === "chat-2" ? planSnapshot() : chatSnapshot(),
  );
  host.reply("load_initial_data", () => ({
    repositories: [{ id: "repo-1", name: "seed-shop", path: "/tmp/seed-shop" }],
    workspaces: [
      { id: "ws-1", name: "seed-shop", repository_id: "repo-1", branch_name: "fix/webhook-sig", worktree_path: "/tmp/ws-1", status: "Active" },
    ],
    worktree_base_dir: "/tmp",
  }));
  host.reply("load_diff_files", () => ({
    files: [
      { path: "src/webhooks/verify.rs", status: "Modified", additions: 84, deletions: 12 },
    ],
    merge_base: "abc123",
    staged_files: null,
  }));
  return host;
}
