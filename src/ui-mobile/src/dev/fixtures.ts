import type { ProviderPlanLimits } from "../client";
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

/** A required question, then an optional free-text one (an ACP elicitation field the schema does not require). */
export const OPTIONAL_QUESTIONS = [
  { ...QUESTIONS[0] },
  { question: "Anything else we should know?", header: "Notes", options: [], multiSelect: false, optional: true },
];

/** A chat's pending question with an optional follow-up, for `?ask=optional` and tests. */
export function optionalQuestionSnapshot() {
  return chatSnapshot({
    pending_controls: [{ tool_use_id: "tool-q", tool_name: "AskUserQuestion", kind: "ask_user_question", input: { questions: OPTIONAL_QUESTIONS } }],
  });
}

/** The ACP permission options a host offers for a command: allow once and allow always, reject once. */
export const ACP_PERMISSION_OPTIONS = [
  { optionId: "allow-once-id", name: "Allow once", kind: "allow_once" },
  { optionId: "allow-always-id", name: "Always allow", kind: "allow_always" },
  { optionId: "reject-once-id", name: "Reject", kind: "reject_once" },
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
      workspace_id: "ws-4",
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
      workspace_id: "ws-3",
      workspace_name: "Webhook signature check",
      chat_session_name: "Webhook signature check",
      chat_session_id: "chat-9",
      latest_tool: { name: "Edit", target: "src/webhooks/verify.rs" },
      started_at: Date.now() - 11 * 60_000,
    }),
    wireRunning({
      workspace_id: "ws-5",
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

const workspace = (id: string, repo: string, name: string, branch: string, extra: Record<string, unknown> = {}) => ({
  id,
  name,
  repository_id: repo,
  branch_name: branch,
  worktree_path: `/tmp/${id}`,
  status: "Active",
  created_at: `2026-12-09T0${id.slice(-1)}:00:00Z`,
  ...extra,
});

/** Six workspaces over two repositories: one asks, one runs, one has a plan, three are idle, asleep or archived. */
export const WORKSPACES = [
  workspace("ws-1", "repo-1", "Saved payment methods", "feat/saved-cards"),
  workspace("ws-3", "repo-1", "Webhook signature check", "fix/webhook-sig"),
  workspace("ws-4", "repo-1", "Order history pagination", "feat/keyset-orders"),
  workspace("ws-6", "repo-1", "Cart badge count", "fix/cart-badge"),
  workspace("ws-2", "repo-2", "Rich data blocks", "feat/rich-data-blocks"),
  workspace("ws-7", "repo-2", "Migrate settings store", "chore/settings-store", { sleeping: true }),
  workspace("ws-8", "repo-2", "Old experiment with a very long workspace name that must wrap", "spike/very-long-branch-name-that-keeps-going-and-going", { status: "Archived" }),
];

const range = (cost: number, sessions: number, success: number, input: number, output: number, byModel: [string | null, number][]) => ({
  cost_usd: cost,
  sessions,
  success_rate: success,
  input_tokens: input,
  output_tokens: output,
  cache_hit_rate: 0.6,
  // `usage_by_model`: sums to `cost_usd`. Codex is $0, as from an older host that leaves estimates out of the figure; `null` is cost with no model recorded.
  by_model: byModel.map(([model, cost_usd]) => ({ model, cost_usd })),
});

export const USAGE_SUMMARY = {
  today: range(41.2, 9, 0.78, 900_000, 300_000, [["claude-opus-5-5", 26.1], ["claude-sonnet-5-5", 9.4], [null, 5.3], ["claude-haiku-5-5", 0.4], ["gpt-6.2-sol", 0]]),
  "30d": range(812.55, 214, 0.74, 21_000_000, 6_400_000, [["claude-opus-5-5", 502.0], ["claude-sonnet-5-5", 190.3], [null, 118.0], ["claude-haiku-5-5", 2.25], ["gpt-6.2-sol", 0]]),
};

/** The three providers as the desktop reports them: Claude read, Codex read, Antigravity not loaded yet. */
export function planLimits(now = Date.now()): { providers: ProviderPlanLimits[] } {
  const window = (key: string, label: string, percent: number, minutes: number) => ({
    key,
    label,
    percent_used: percent,
    resets_at_ms: now + minutes * 60_000,
    display: `${percent}%`,
    exhausted: percent >= 100,
  });
  return {
    providers: [
      { provider: "claude", available: true, reason: null, plan: "Max", fetched_at_ms: now, windows: [window("session_5h", "Session (5h)", 62, 108), window("week_all", "Weekly", 34, 4300)] },
      { provider: "codex", available: true, reason: null, plan: null, fetched_at_ms: now, windows: [window("codex_primary", "Weekly", 31, 2900)] },
      { provider: "antigravity", available: false, reason: "not_loaded", plan: null, fetched_at_ms: null, windows: [] },
    ],
  };
}

/** What `list_models` returns: the Claude Code backend with an empty list (its models are the desktop's TS registry), plus Codex. */
export const MODEL_LIST = {
  backends: [
    { id: "anthropic", label: "Claude Code", kind: "anthropic", default_model: "opus", models: [], supports_thinking: true, supports_effort: true, supports_fast_mode: true, reasoning: "claude" },
    {
      id: "codex",
      label: "Codex",
      kind: "codex_native",
      default_model: "gpt-6.2-sol",
      models: [{ id: "gpt-6.2-sol", label: "GPT-6.2 Sol", context_window_tokens: 400000 }],
      supports_thinking: false,
      supports_effort: true,
      supports_fast_mode: false,
      reasoning: "codex",
    },
  ],
  default_backend_id: "anthropic",
};

export const DIFF_FILES = [
  { path: "src/webhooks/verify.rs", status: "Modified", additions: 18, deletions: 3 },
  { path: "src/webhooks/handler.rs", status: "Modified", additions: 6, deletions: 2 },
  { path: "src/webhooks/webhooks_with_a_really_long_file_name_that_wraps_on_a_phone.rs", status: "Added", additions: 52, deletions: 0 },
  { path: "CHANGELOG.md", status: "Modified", additions: 2, deletions: 0 },
];

export const COMMITS = [
  { hash: "a1b2c3d4e5f6", short_hash: "a1b2c3d", subject: "Reject stale webhook timestamps", author: "Claude", date: "2026-12-09T09:40:00Z", additions: 18, deletions: 3, files_changed: 2 },
  { hash: "b2c3d4e5f6a1", short_hash: "b2c3d4e", subject: "Sign the timestamp with the body", author: "Claude", date: "2026-12-09T09:10:00Z", additions: 52, deletions: 0, files_changed: 1 },
  { hash: "c3d4e5f6a1b2", short_hash: "c3d4e5f", subject: "Changelog", author: "Claude", date: "2026-12-09T08:30:00Z", additions: 2, deletions: 0, files_changed: 1 },
];

function line(kind: "Context" | "Added" | "Removed", content: string, oldN: number | null, newN: number | null) {
  return { line_type: kind, content, old_line_number: oldN, new_line_number: newN };
}

export function fileDiff(path: string) {
  return {
    path,
    is_binary: false,
    hunks: [
      {
        old_start: 40,
        new_start: 40,
        header: "@@ -40,6 +40,9 @@ fn verify_signature",
        lines: [
          line("Context", "    let sig = header(&req)?;", 40, 40),
          line("Added", "    let ts = timestamp(&req)?;", null, 41),
          line("Added", "    if now() - ts > TOLERANCE {", null, 42),
          line("Added", "        return Err(Stale);", null, 43),
          line("Added", "    }", null, 44),
          line("Removed", "    hmac_eq(sig, body)", 41, null),
          line("Added", "    hmac_eq(sig, &signed(ts, body)).map_err(|e| VerifyError::Mismatch { expected: e.expected, actual: e.actual })", null, 45),
        ],
      },
      {
        old_start: 90,
        new_start: 93,
        header: "@@ -90,3 +93,4 @@ fn tolerance",
        lines: [line("Context", "const TOLERANCE: i64 = 300;", 90, 93), line("Added", "const MAX_SKEW: i64 = 30;", null, 94)],
      },
    ],
  };
}

export interface FixtureOptions {
  profile?: HostProfile;
  /** Start with nothing waiting. */
  empty?: boolean;
  /** The phone's role on the host. */
  role?: string;
  /** Replace the features the host advertises. */
  features?: string[];
}

/** A mock host with the fixtures above, connected as `saved-1`. */
export function fixtureHost(options: FixtureOptions = {}): MockHost {
  const host = new MockHost({ profile: options.profile ?? "desktop", role: options.role, features: options.features });
  host.setInbox(options.empty ? { needs_you: [], running: [] } : INBOX);
  const workspaces = WORKSPACES.map((w) => ({ ...w }));
  host.reply("get_chat_snapshot", (p) =>
    p.chat_session_id === "chat-2" ? planSnapshot() : chatSnapshot(),
  );
  host.reply("load_initial_data", () => ({
    repositories: [
      { id: "repo-1", name: "seed-shop", path: "/tmp/seed-shop", base_branch: "main" },
      { id: "repo-2", name: "claudette", path: "/tmp/claudette", base_branch: "main" },
    ],
    workspaces,
    worktree_base_dir: "/tmp",
    default_branches: { "repo-1": "origin/main", "repo-2": "origin/main" },
  }));
  const setStatus = (id: unknown, status: string) => {
    const w = workspaces.find((x) => x.id === id);
    if (!w) throw "Workspace not found";
    w.status = status;
    return null;
  };
  host.reply("archive_workspace", (p) => setStatus(p.workspace_id, "Archived"));
  host.reply("restore_workspace", (p) => setStatus(p.workspace_id, "Active"));
  host.reply("create_workspace", (p) => {
    const w = workspace(`ws-${workspaces.length + 20}`, String(p.repo_id), String(p.name), `claudette/${String(p.name)}`);
    workspaces.push(w);
    return { workspace: w, default_session_id: `chat-new-${w.id}`, setup_result: null };
  });
  host.reply("get_workspace_churn", (p) =>
    (Array.isArray(p.workspace_ids) ? p.workspace_ids : []).map((id) => ({
      workspace_id: id,
      additions: id === "ws-3" ? 84 : id === "ws-6" ? 18 : 0,
      deletions: id === "ws-3" ? 12 : id === "ws-6" ? 4 : 0,
      commits: id === "ws-3" || id === "ws-6" ? 3 : 0,
    })),
  );
  host.reply("list_chat_sessions", (p) => [{ ...SESSION, id: p.workspace_id === "ws-3" ? "chat-9" : "chat-1", workspace_id: p.workspace_id }]);
  host.reply("get_usage_summary", () => USAGE_SUMMARY);
  host.reply("get_plan_limits", () => planLimits());
  host.reply("list_models", () => MODEL_LIST);
  host.reply("send_chat_photos", () => ({ ok: true }));
  host.reply("load_diff_files", () => ({ files: DIFF_FILES, merge_base: "abc123", staged_files: null }));
  host.reply("load_file_diff", (p) => fileDiff(String(p.file_path)));
  host.reply("list_workspace_commits", () => ({ merge_base: "abc123", commits: COMMITS, truncated: false }));
  host.reply("get_pr_status", (p) => ({
    workspace_id: p.workspace_id,
    provider: "github",
    pull_request: null,
    checks: [
      { name: "Tests passed · 412", status: "success", url: null, started_at: null },
      { name: "CI running", status: "pending", url: null, started_at: null },
    ],
    ci_status: "pending",
    error: null,
  }));
  return host;
}
