import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { forgetSessions, rememberSession } from "../../chat/sessionSettings";
import { BASELINE_FEATURES } from "../../client";
import { MACHINE, setup } from "../../test/harness";
import { storingHost } from "../../test/storingHost";
import { hunkRange, quoteHunk } from "./format";
import { ChangesScreen, type ChangesScreenProps } from "./ChangesScreen";

const TARGET = { workspaceId: "ws-3", name: "Webhook signature check", branch: "fix/webhook-sig", worktreePath: "/tmp/ws-3", base: "main", archived: false };

function ui(overrides: Partial<ChangesScreenProps> = {}) {
  return <ChangesScreen machine={MACHINE} target={TARGET} onBack={vi.fn()} onPairAgain={vi.fn()} onOpenChat={vi.fn()} {...overrides} />;
}

const VERIFY = "src/webhooks/verify.rs";
const fileButton = (path: string) => screen.getByRole("button", { name: new RegExp(`^${path.replace(/[.*+?^${}()|[\]\\/]/g, "\\$&")},`) });

async function openHunk(renderUi: (e: React.ReactElement) => unknown, overrides: Partial<ChangesScreenProps> = {}) {
  renderUi(ui(overrides));
  await userEvent.click(await waitFor(() => fileButton(VERIFY)));
  await screen.findByText("Hunk 1 of 2");
}

describe("states", () => {
  it("shows a loading notice while the host has not answered", async () => {
    const { host, renderUi } = await setup();
    host.hold("load_diff_files");
    renderUi(ui());
    expect(await screen.findByText(/Asking .* for the latest/)).toBeInTheDocument();
  });

  it("says it is connecting while the host's features are unknown", async () => {
    const { renderUi } = await setup({ connect: false });
    renderUi(ui());
    expect(await screen.findByRole("heading", { name: "Connecting" })).toBeInTheDocument();
  });

  it("asks for a desktop update when the host cannot diff", async () => {
    const { renderUi } = await setup({ features: BASELINE_FEATURES.filter((f) => f !== "diff") });
    renderUi(ui());
    expect(await screen.findByText("Update Claudette on your desktop")).toBeInTheDocument();
  });

  it("lists the changed files with counts, the long name wrapping, and asks to choose one", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    expect(await screen.findByRole("button", { name: /^src\/webhooks\/verify\.rs, modified/ })).toBeInTheDocument();
    expect(screen.getByText("+52")).toBeInTheDocument();
    expect(screen.getByText("Choose a file to read its changes.")).toBeInTheDocument();
    expect(screen.getByText(/branch|fix\/webhook-sig/)).toBeInTheDocument();
  });

  it("marks an untracked file New, not +0 -0, and keeps counts on the others", async () => {
    const notes = { path: "notes.txt", status: "Added", additions: 0, deletions: 0 };
    const edited = { path: "edit.rs", status: "Modified", additions: 3, deletions: 1 };
    const { renderUi } = await setup({
      configure: (h) =>
        h.reply("load_diff_files", () => ({
          files: [edited, notes],
          merge_base: "abc",
          staged_files: { committed: [], staged: [], unstaged: [edited], untracked: [notes] },
        })),
    });
    renderUi(ui());
    const row = await screen.findByRole("button", { name: /^notes\.txt,/ });
    expect(row).toHaveAccessibleName("notes.txt, added, new, untracked");
    expect(within(row).getByText("New")).toBeInTheDocument();
    expect(within(row).queryByText("+0")).not.toBeInTheDocument();
    const other = screen.getByRole("button", { name: /^edit\.rs,/ });
    expect(within(other).getByText("+3")).toBeInTheDocument();
    expect(within(other).queryByText("New")).not.toBeInTheDocument();
  });

  it("says so when nothing changed", async () => {
    const { renderUi } = await setup({ configure: (h) => h.reply("load_diff_files", () => ({ files: [], merge_base: "abc", staged_files: null })) });
    renderUi(ui());
    expect(await screen.findByText("No changes yet")).toBeInTheDocument();
  });

  it("shows the reason and a retry when the files do not load", async () => {
    let fail = true;
    const { renderUi } = await setup({
      configure: (h) =>
        h.reply("load_diff_files", () => {
          if (fail) throw "git is busy";
          return { files: [], merge_base: "abc", staged_files: null };
        }),
    });
    renderUi(ui());
    expect(await screen.findByText("git is busy")).toBeInTheDocument();
    fail = false;
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("No changes yet")).toBeInTheDocument();
  });

  it("keeps the files with 'last updated' offline and shows what changed while away after a reconnect", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByRole("button", { name: /^src\/webhooks\/verify\.rs/ });
    act(() => host.drop("saved-1"));
    expect(await screen.findByText(/Last updated/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /^src\/webhooks\/verify\.rs/ })).toBeInTheDocument();
    host.reply("load_diff_files", () => ({ files: [{ path: "new.rs", status: "Added", additions: 1, deletions: 0 }], merge_base: "abc", staged_files: null }));
    act(() => host.reconnect("saved-1"));
    expect(await screen.findByRole("button", { name: /^new\.rs, added/ })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^src\/webhooks\/verify\.rs/ })).not.toBeInTheDocument();
  });

  it("reloads the open file's diff after a reconnect", async () => {
    const { host, renderUi } = await setup();
    await openHunk(renderUi);
    expect(screen.getByText(/let ts = timestamp/)).toBeInTheDocument();
    act(() => host.drop("saved-1"));
    host.reply("load_file_diff", () => ({ path: VERIFY, is_binary: false, hunks: [{ old_start: 1, new_start: 1, header: "@@ -1 +1 @@", lines: [{ line_type: "Added", content: "fresh line", old_line_number: null, new_line_number: 1 }] }] }));
    act(() => host.reconnect("saved-1"));
    expect(await screen.findByText("fresh line")).toBeInTheDocument();
  });
});

describe("the hunk view", () => {
  it("shows one hunk at a time with signs and line numbers, and pages between them", async () => {
    const { renderUi } = await setup();
    await openHunk(renderUi);
    const lines = within(screen.getByRole("list", { name: "Changed lines" })).getAllByRole("listitem");
    expect(lines).toHaveLength(7);
    expect(within(lines[1]).getByLabelText("added")).toBeInTheDocument();
    expect(within(lines[5]).getByLabelText("removed")).toBeInTheDocument();
    expect(screen.getByText("@@ -40,6 +40,9 @@ fn verify_signature")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Next hunk" }));
    expect(screen.getByText("Hunk 2 of 2")).toBeInTheDocument();
    expect(screen.getByText("const MAX_SKEW: i64 = 30;")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Next hunk" })).toBeDisabled();
  });

  it("says a binary file has no preview", async () => {
    const { renderUi } = await setup({ configure: (h) => h.reply("load_file_diff", (p) => ({ path: p.file_path, hunks: [], is_binary: true })) });
    renderUi(ui());
    await userEvent.click(await waitFor(() => fileButton(VERIFY)));
    expect(await screen.findByText("Binary file: no preview.")).toBeInTheDocument();
  });

  it("asks for the file's diff against the merge base in the workspace's worktree", async () => {
    const { host, renderUi } = await setup();
    await openHunk(renderUi);
    expect(host.rpcCalls("load_file_diff")[0].params).toMatchObject({ worktree_path: "/tmp/ws-3", file_path: VERIFY, merge_base: "abc123" });
  });
});

describe("commits and checks", () => {
  it("lists commits newest first with the count on the tab", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    await userEvent.click(await screen.findByRole("radio", { name: "Commits 3" }));
    expect(await screen.findByText("Reject stale webhook timestamps")).toBeInTheDocument();
    expect(screen.getByText(/a1b2c3d · Claude/)).toBeInTheDocument();
  });

  it("shows checks with their status", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    await userEvent.click(await screen.findByRole("radio", { name: "Checks" }));
    expect(await screen.findByText("Tests passed · 412")).toBeInTheDocument();
    expect(screen.getByText("Passed")).toBeInTheDocument();
    expect(screen.getAllByText("Running").length).toBeGreaterThan(0);
  });

  it("says the checks come with a pull request when there is none", async () => {
    const { renderUi } = await setup({
      configure: (h) => h.reply("get_pr_status", (p) => ({ workspace_id: p.workspace_id, provider: "github", pull_request: null, checks: [], ci_status: null, error: null })),
    });
    renderUi(ui());
    await userEvent.click(await screen.findByRole("radio", { name: "Checks" }));
    expect(await screen.findByText("Checks appear once this branch has a pull request.")).toBeInTheDocument();
  });

  it("shows the provider's error beside what it has", async () => {
    const { renderUi } = await setup({
      configure: (h) => h.reply("get_pr_status", (p) => ({ workspace_id: p.workspace_id, provider: "github", pull_request: null, checks: [], ci_status: null, error: "gh is not signed in" })),
    });
    renderUi(ui());
    await userEvent.click(await screen.findByRole("radio", { name: "Checks" }));
    expect(await screen.findByText("gh is not signed in")).toBeInTheDocument();
  });

  it("on a headless server there are no Checks tab and no Open PR", async () => {
    const { renderUi } = await setup({ profile: "server" });
    renderUi(ui());
    await screen.findByRole("radio", { name: /Commits/ });
    expect(screen.queryByRole("radio", { name: "Checks" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Open PR" })).not.toBeInTheDocument();
  });
});

describe("Comment", () => {
  it("a second tap while the first is in flight does not send the comment twice", async () => {
    const { host, renderUi } = await setup();
    await openHunk(renderUi);
    await userEvent.click(screen.getByRole("button", { name: "Comment" }));
    await userEvent.type(screen.getByRole("textbox", { name: "Your comment" }), "Looks off");
    const held = host.hold("send_chat_message");
    const button = screen.getByRole("button", { name: "Send" });
    act(() => {
      button.click();
      button.click();
    });
    await waitFor(() => expect(held).toHaveLength(1));
    expect(host.rpcCalls("send_chat_message")).toHaveLength(1);
  });

  it("quotes the hunk and the comment in one chat message, sent once", async () => {
    const { host, renderUi } = await setup();
    await openHunk(renderUi);
    await userEvent.click(screen.getByRole("button", { name: "Comment" }));
    await userEvent.type(screen.getByRole("textbox", { name: "Your comment" }), "Use a constant for the tolerance");
    await userEvent.click(screen.getByRole("button", { name: "Send" }));
    await waitFor(() => expect(host.rpcCalls("send_chat_message")).toHaveLength(1));
    const params = host.rpcCalls("send_chat_message")[0].params;
    expect(params.chat_session_id).toBe("chat-9");
    expect(params.message_id).toEqual(expect.any(String));
    expect(params.content).toBe(
      [
        "About `src/webhooks/verify.rs`, lines 40-45:",
        "",
        "```diff",
        "@@ -40,6 +40,9 @@ fn verify_signature",
        "     let sig = header(&req)?;",
        "+    let ts = timestamp(&req)?;",
        "+    if now() - ts > TOLERANCE {",
        "+        return Err(Stale);",
        "+    }",
        "-    hmac_eq(sig, body)",
        "+    hmac_eq(sig, &signed(ts, body)).map_err(|e| VerifyError::Mismatch { expected: e.expected, actual: e.actual })",
        "```",
        "",
        "Use a constant for the tolerance",
      ].join("\n"),
    );
    expect(String(params.content)).toContain("+    let ts = timestamp(&req)?;");
    expect(String(params.content)).toContain("-    hmac_eq(sig, body)");
    expect(await screen.findByText("Comment sent to the chat.")).toBeInTheDocument();
  });

  it("keeps the chat's plan mode and model the host reports (a comment does not drop plan mode)", async () => {
    const { host, renderUi } = await setup({
      configure: (h) =>
        h.reply("get_chat_snapshot", () => ({
          session: { id: "chat-9" },
          messages: [],
          has_more: false,
          total_count: 0,
          turn_settings: { plan_mode: true, model: "haiku", backend_id: "anthropic" },
        })),
    });
    await openHunk(renderUi);
    await userEvent.click(screen.getByRole("button", { name: "Comment" }));
    await userEvent.type(screen.getByRole("textbox", { name: "Your comment" }), "Use a constant");
    await userEvent.click(screen.getByRole("button", { name: "Send" }));
    await waitFor(() => expect(host.rpcCalls("send_chat_message")).toHaveLength(1));
    const params = host.rpcCalls("send_chat_message")[0].params;
    expect({ plan_mode: params.plan_mode, model: params.model, backend_id: params.backend_id }).toEqual({
      plan_mode: true,
      model: "haiku",
      backend_id: "anthropic",
    });
  });

  it("does not send a remembered model the host no longer lists (an older host that reports nothing)", async () => {
    forgetSessions();
    rememberSession(MACHINE.id, "chat-9", { plan: true, model: { backend_id: "anthropic", model: "retired-model", label: "Retired" } });
    const { host, renderUi } = await setup();
    await openHunk(renderUi);
    await userEvent.click(screen.getByRole("button", { name: "Comment" }));
    await userEvent.type(screen.getByRole("textbox", { name: "Your comment" }), "Use a constant");
    await userEvent.click(screen.getByRole("button", { name: "Send" }));
    await waitFor(() => expect(host.rpcCalls("send_chat_message")).toHaveLength(1));
    const params = host.rpcCalls("send_chat_message")[0].params;
    expect(host.rpcCalls("list_models")).not.toHaveLength(0);
    expect({ plan_mode: params.plan_mode, model: params.model, backend_id: params.backend_id }).toEqual({
      plan_mode: true,
      model: undefined,
      backend_id: undefined,
    });
    forgetSessions();
  });

  it("keeps the sheet and text when the host refuses, and the retry takes a NEW message id", async () => {
    const store = storingHost(["host_error", "ok"]);
    const { host, renderUi } = await setup({ configure: (h) => h.reply("send_chat_message", store.handler) });
    await openHunk(renderUi);
    await userEvent.click(screen.getByRole("button", { name: "Comment" }));
    await userEvent.type(screen.getByRole("textbox", { name: "Your comment" }), "Rename this");
    await userEvent.click(screen.getByRole("button", { name: "Send" }));
    expect(await screen.findByText("The agent could not start")).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Your comment" })).toHaveValue("Rename this");
    await userEvent.click(screen.getByRole("button", { name: "Send" }));
    expect(await screen.findByText("Comment sent to the chat.")).toBeInTheDocument();
    const [a, b] = host.rpcCalls("send_chat_message");
    expect(a.params.message_id).not.toBe(b.params.message_id);
  });

  it("after a lost reply the retry repeats the id, and the host's key error counts as sent", async () => {
    const store = storingHost(["lost_reply"]);
    const { host, renderUi } = await setup({ configure: (h) => h.reply("send_chat_message", store.handler) });
    await openHunk(renderUi);
    await userEvent.click(screen.getByRole("button", { name: "Comment" }));
    await userEvent.type(screen.getByRole("textbox", { name: "Your comment" }), "Rename this");
    await userEvent.click(screen.getByRole("button", { name: "Send" }));
    await screen.findByText("The connection dropped");
    await userEvent.click(screen.getByRole("button", { name: "Send" }));
    expect(await screen.findByText("Comment sent to the chat.")).toBeInTheDocument();
    const [a, b] = host.rpcCalls("send_chat_message");
    expect(a.params.message_id).toBe(b.params.message_id);
  });

  it("a host error is never read as 'already sent'", async () => {
    let n = 0;
    const { renderUi } = await setup({
      configure: (h) =>
        h.reply("send_chat_message", () => {
          throw n++ === 0 ? "The agent could not start" : "UNIQUE constraint failed: chat_messages.id";
        }),
    });
    await openHunk(renderUi);
    await userEvent.click(screen.getByRole("button", { name: "Comment" }));
    await userEvent.type(screen.getByRole("textbox", { name: "Your comment" }), "Rename this");
    await userEvent.click(screen.getByRole("button", { name: "Send" }));
    await screen.findByText("The agent could not start");
    await userEvent.click(screen.getByRole("button", { name: "Send" }));
    expect(await screen.findByText("UNIQUE constraint failed: chat_messages.id")).toBeInTheDocument();
    expect(screen.queryByText("Comment sent to the chat.")).not.toBeInTheDocument();
  });

  it("is disabled until a hunk is on screen", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    await screen.findByRole("button", { name: /^src\/webhooks\/verify\.rs/ });
    expect(screen.getByRole("button", { name: "Comment" })).toBeDisabled();
  });

  it("is hidden from a Viewer, who is told why", async () => {
    const { renderUi } = await setup({ role: "viewer" });
    renderUi(ui());
    await screen.findByRole("button", { name: /^src\/webhooks\/verify\.rs/ });
    expect(screen.queryByRole("button", { name: "Comment" })).not.toBeInTheDocument();
    expect(screen.getByText("View only: this phone's role cannot comment.")).toBeInTheDocument();
  });
});

describe("Open PR", () => {
  const openSheet = async () => {
    await userEvent.click(await screen.findByRole("button", { name: "Open PR" }));
    return screen.getByRole("dialog");
  };

  it("a second tap while the first is in flight does not open a second pull request", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    const dialog = await openSheet();
    const held = host.hold("create_pull_request");
    const button = within(dialog).getByRole("button", { name: "Open PR" });
    act(() => {
      button.click();
      button.click();
    });
    await waitFor(() => expect(held).toHaveLength(1));
    expect(host.rpcCalls("create_pull_request")).toHaveLength(1);
  });

  it("locks Cancel and the footer's Open PR while a request is open, so closing and reopening cannot send a second one", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    const dialog = await openSheet();
    const held = host.hold("create_pull_request");
    await userEvent.click(within(dialog).getByRole("button", { name: "Open PR" }));
    await waitFor(() => expect(held).toHaveLength(1));
    expect(within(dialog).getByRole("button", { name: "Cancel" })).toBeDisabled();
    for (const b of screen.getAllByRole("button", { name: "Open PR", hidden: true })) expect(b).toBeDisabled();
    await userEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(screen.getByRole("dialog")).toBeInTheDocument();
    expect(host.rpcCalls("create_pull_request")).toHaveLength(1);
  });

  it("keeps the host's refusal when the sheet is closed and opened again, with what was typed", async () => {
    const { renderUi } = await setup({ configure: (h) => h.reply("create_pull_request", () => { throw "Workspace has no worktree"; }) });
    renderUi(ui());
    const dialog = await openSheet();
    await userEvent.type(within(dialog).getByRole("textbox", { name: "Description" }), "Because");
    await userEvent.click(within(dialog).getByRole("button", { name: "Open PR" }));
    expect(await within(dialog).findByText("Workspace has no worktree")).toBeInTheDocument();
    await userEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    await userEvent.click(screen.getByRole("button", { name: "Open PR" }));
    const again = await screen.findByRole("dialog");
    expect(within(again).getByText("Workspace has no worktree")).toBeInTheDocument();
    expect(within(again).getByRole("textbox", { name: "Description" })).toHaveValue("Because");
  });

  it("sends the sheet's title, description, base and draft once, then shows the pull request", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    const dialog = await openSheet();
    expect(within(dialog).getByRole("textbox", { name: "Title" })).toHaveValue("Reject stale webhook timestamps");
    expect(within(dialog).getByRole("textbox", { name: "Base branch" })).toHaveValue("main");
    await userEvent.type(within(dialog).getByRole("textbox", { name: "Description" }), "Rejects old timestamps");
    await userEvent.click(within(dialog).getByRole("switch", { name: "Open as draft" }));
    await userEvent.click(within(dialog).getByRole("button", { name: "Open PR" }));
    await waitFor(() => expect(host.rpcCalls("create_pull_request")).toHaveLength(1));
    expect(host.rpcCalls("create_pull_request")[0].params).toEqual({
      workspace_id: "ws-3",
      title: "Reject stale webhook timestamps",
      body: "Rejects old timestamps",
      base: "main",
      draft: true,
    });
    expect(await screen.findByText("#1 · draft")).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(screen.queryByText(/already had this pull request/)).not.toBeInTheDocument();
  });

  it("shows the existing pull request when the branch already had one", async () => {
    const { renderUi } = await setup({
      configure: (h) =>
        h.reply("create_pull_request", () => ({
          created: false,
          pull_request: { number: 412, title: "Webhook signature check", state: "open", url: "https://example.invalid/pr/412", author: "a", branch: "fix/webhook-sig", base: "main", draft: false, ci_status: null },
        })),
    });
    renderUi(ui());
    await openSheet();
    await userEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Open PR" }));
    expect(await screen.findByText(/^.412 · open$/)).toBeInTheDocument();
    expect(screen.getByText(/already had this pull request/)).toBeInTheDocument();
  });

  it("shows the host's refusal as sent and keeps the sheet", async () => {
    const { host, renderUi } = await setup({
      configure: (h) =>
        h.reply("create_pull_request", () => {
          throw "The branch fix/webhook-sig has not been pushed";
        }),
    });
    renderUi(ui());
    await openSheet();
    await userEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Open PR" }));
    expect(await screen.findByText("The branch fix/webhook-sig has not been pushed")).toBeInTheDocument();
    expect(screen.getByRole("dialog")).toBeInTheDocument();
    expect(host.rpcCalls("create_pull_request")).toHaveLength(1);
  });

  it("will not open without a title", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    const dialog = await openSheet();
    await userEvent.clear(within(dialog).getByRole("textbox", { name: "Title" }));
    expect(within(dialog).getByRole("button", { name: "Open PR" })).toBeDisabled();
  });

  it("is disabled for an archived workspace", async () => {
    const { renderUi } = await setup();
    renderUi(ui({ target: { ...TARGET, archived: true } }));
    expect(await screen.findByRole("button", { name: "Open PR" })).toBeDisabled();
  });

  it("is hidden from a Collaborator, who is told why", async () => {
    const { renderUi } = await setup({ role: "collaborator" });
    renderUi(ui());
    await screen.findByRole("button", { name: /^src\/webhooks\/verify\.rs/ });
    expect(screen.queryByRole("button", { name: "Open PR" })).not.toBeInTheDocument();
    expect(screen.getByText("View only: this phone's role cannot open a pull request.")).toBeInTheDocument();
  });

  it("shows the pull request the checks know about", async () => {
    const { renderUi } = await setup({
      configure: (h) =>
        h.reply("get_pr_status", (p) => ({
          workspace_id: p.workspace_id,
          provider: "github",
          pull_request: { number: 7, title: "Existing", state: "open", url: "https://example.invalid/pr/7", author: "a", branch: "fix/webhook-sig", base: "main", draft: false, ci_status: null },
          checks: [],
          ci_status: null,
          error: null,
        })),
    });
    renderUi(ui());
    expect(await screen.findByText("#7 · open")).toBeInTheDocument();
  });
});

describe("format", () => {
  const line = (line_type: "Context" | "Added" | "Removed", content: string, old: number | null, next: number | null) => ({ line_type, content, old_line_number: old, new_line_number: next });

  it("cuts a very long hunk and says so", () => {
    const lines = Array.from({ length: 100 }, (_, i) => line("Added", `l${i}`, null, i + 1));
    const text = quoteHunk("a.rs", { old_start: 1, new_start: 1, header: "@@", lines }, "hi");
    expect(text).toContain("... 20 more lines");
    expect(text).toContain("lines 1-100");
    expect(text.endsWith("hi")).toBe(true);
  });

  it("takes the range from the new side only: a hunk on new lines 93-94 is 93-94, not 90-94", () => {
    const hunk = { old_start: 91, new_start: 93, header: "@@ -91,1 +93,2 @@", lines: [line("Removed", "old", 91, null), line("Added", "new", null, 93), line("Added", "newer", null, 94)] };
    expect(hunkRange(hunk)).toEqual([93, 94]);
    expect(quoteHunk(VERIFY, hunk, "x")).toContain("`src/webhooks/verify.rs`, lines 93-94:");
  });

  it("uses the old side for a pure deletion", () => {
    const hunk = { old_start: 10, new_start: 9, header: "@@ -10,2 +9,0 @@", lines: [line("Removed", "a", 10, null), line("Removed", "b", 11, null)] };
    expect(hunkRange(hunk)).toEqual([10, 11]);
  });

  it("fences a hunk that itself contains a code fence with a longer fence, so the comment stays outside", () => {
    const hunk = { old_start: 1, new_start: 1, header: "@@ -1,1 +1,4 @@", lines: [line("Added", "```rust", null, 1), line("Added", "fn main() {}", null, 2), line("Added", "```", null, 3), line("Added", "Done.", null, 4)] };
    expect(quoteHunk("README.md", hunk, "Why this block?")).toBe(
      ["About `README.md`, lines 1-4:", "", "````diff", "@@ -1,1 +1,4 @@", "+```rust", "+fn main() {}", "+```", "+Done.", "````", "", "Why this block?"].join("\n"),
    );
  });
});
