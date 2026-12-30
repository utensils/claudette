import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { MockHost } from "../client/mockHost";
import { MACHINE, setup } from "../test/harness";
import { InboxScreen } from "./InboxScreen";

function ui(overrides: Partial<Parameters<typeof InboxScreen>[0]> = {}) {
  return <InboxScreen machine={MACHINE} onPairAgain={vi.fn()} onOpenChat={vi.fn()} onReviewPlan={vi.fn()} {...overrides} />;
}

const cardOf = (name: string) => screen.getByRole("heading", { name }).closest("article") as HTMLElement;
const heading = (name: string) => screen.findByRole("heading", { name });
const inCard = (name: string, button: string) => {
  const root = cardOf(name);
  return Array.from(root.querySelectorAll("button")).find((b) => b.textContent === button) as HTMLButtonElement;
};

describe("states", () => {
  it("says it is connecting while the host's features are unknown", async () => {
    const { renderUi } = await setup({ connect: false });
    renderUi(ui());
    expect(await screen.findByRole("heading", { name: "Connecting" })).toBeInTheDocument();
  });

  it("asks for a desktop update when the host has no inbox", async () => {
    const { renderUi } = await setup({ profile: "legacy-desktop" });
    renderUi(ui());
    expect(await screen.findByText("Update Claudette on your desktop")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Answer" })).not.toBeInTheDocument();
  });

  it("shows an empty inbox", async () => {
    const { renderUi } = await setup({ empty: true });
    renderUi(ui());
    expect(await screen.findByText("All clear")).toBeInTheDocument();
  });

  it("shows needs-you cards, then running agents with their live line", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    await heading("Saved payment methods");
    expect(screen.getByRole("heading", { name: "Order history pagination" })).toBeInTheDocument();
    expect(screen.getByText("Edit · src/webhooks/verify.rs")).toBeInTheDocument();
    expect(screen.getByRole("list", { name: "Running agents" })).toBeInTheDocument();
  });

  it("shows an error with a retry when the first fetch fails, and loads on retry", async () => {
    let fail = true;
    const { renderUi } = await setup({
      configure: (host) =>
        host.reply("get_inbox", () => {
          if (fail) throw "The host broke";
          return { needs_you: [], running: [], summary: { running: 0, needs_you: 0 } };
        }),
    });
    renderUi(ui());
    expect(await screen.findByText("The inbox did not load")).toBeInTheDocument();
    expect(screen.getByText("The host broke")).toBeInTheDocument();
    fail = false;
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("All clear")).toBeInTheDocument();
  });
});

describe("actions", () => {
  it("Approve sends the plan approval with the item's ids and removes the card", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await heading("Order history pagination");
    await userEvent.click(inCard("Order history pagination", "Approve"));
    await waitFor(() => expect(screen.queryByRole("heading", { name: "Order history pagination" })).not.toBeInTheDocument());
    const [call] = host.rpcCalls("submit_plan_approval");
    expect(call.params).toMatchObject({ chat_session_id: "chat-2", tool_use_id: "tool-p", approved: true });
  });

  it("Deny and Allow once call the approval method for their item", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await heading("Rich data blocks");
    await userEvent.click(inCard("Rich data blocks", "Deny"));
    await waitFor(() => expect(host.rpcCalls("submit_agent_approval")).toHaveLength(1));
    expect(host.rpcCalls("submit_agent_approval")[0].params).toMatchObject({
      chat_session_id: "chat-3",
      tool_use_id: "tool-x",
      approved: false,
    });
    expect(screen.queryByRole("heading", { name: "Rich data blocks" })).not.toBeInTheDocument();
  });

  it("Allow once approves", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await heading("Rich data blocks");
    await userEvent.click(inCard("Rich data blocks", "Allow once"));
    await waitFor(() => expect(host.rpcCalls("submit_agent_approval")).toHaveLength(1));
    expect(host.rpcCalls("submit_agent_approval")[0].params).toMatchObject({ approved: true });
  });

  it("puts the card back, with the reason, when an answer fails", async () => {
    const { host, renderUi } = await setup({
      configure: (h) =>
        h.reply("submit_agent_approval", () => {
          throw "The agent is not running";
        }),
    });
    renderUi(ui());
    await heading("Rich data blocks");
    await userEvent.click(inCard("Rich data blocks", "Allow once"));
    expect(await screen.findByText("The agent is not running")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Rich data blocks" })).toBeInTheDocument();
    expect(host.rpcCalls("submit_agent_approval")).toHaveLength(1);
  });

  it("opens the chat and the plan with the item's ids", async () => {
    const onOpenChat = vi.fn();
    const onReviewPlan = vi.fn();
    const { renderUi } = await setup();
    renderUi(ui({ onOpenChat, onReviewPlan }));
    await heading("Order history pagination");
    await userEvent.click(inCard("Order history pagination", "Review plan"));
    expect(onReviewPlan).toHaveBeenCalledWith({
      chatSessionId: "chat-2",
      workspaceId: "ws-4",
      toolUseId: "tool-p",
      title: "Order history pagination",
    });
    await userEvent.click(screen.getByRole("button", { name: "Open chat: Rich data blocks" }));
    expect(onOpenChat).toHaveBeenCalledWith({ chatSessionId: "chat-3", workspaceId: "ws-2", title: "Rich data blocks" });
  });
});

describe("the question sheet", () => {
  async function open() {
    const ctx = await setup();
    ctx.renderUi(ui());
    await heading("Saved payment methods");
    await userEvent.click(screen.getByRole("button", { name: "Answer" }));
    await screen.findByText("Question 1 of 2");
    return ctx;
  }

  it("answers two questions, each option with its description, and removes the card", async () => {
    const { host } = await open();
    expect(screen.getByText("Fast duplicate checks. Needs a migration and a retention rule.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Next" })).toBeDisabled();
    await userEvent.click(screen.getByRole("button", { name: /Our own table/ }));
    await userEvent.click(screen.getByRole("button", { name: "Next" }));
    await screen.findByText("Question 2 of 2");
    await userEvent.click(screen.getByRole("button", { name: /30 days/ }));
    await userEvent.click(screen.getByRole("button", { name: "Send" }));
    await waitFor(() => expect(host.rpcCalls("submit_agent_answer")).toHaveLength(1));
    expect(host.rpcCalls("submit_agent_answer")[0].params).toMatchObject({
      chat_session_id: "chat-1",
      tool_use_id: "tool-q",
      answers: { "Where should card fingerprints live?": "Our own table", "Which retention rule applies?": "30 days" },
    });
    await waitFor(() => expect(screen.queryByRole("heading", { name: "Saved payment methods" })).not.toBeInTheDocument());
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("leaves a skipped question out of the answer", async () => {
    const { host } = await open();
    await userEvent.click(screen.getByRole("button", { name: "Skip" }));
    await screen.findByText("Question 2 of 2");
    await userEvent.click(screen.getByRole("button", { name: /Until the card is removed/ }));
    await userEvent.click(screen.getByRole("button", { name: "Send" }));
    await waitFor(() => expect(host.rpcCalls("submit_agent_answer")).toHaveLength(1));
    expect(host.rpcCalls("submit_agent_answer")[0].params.answers).toEqual({
      "Which retention rule applies?": "Until the card is removed",
    });
  });

  it("does not send an option that was picked and then skipped", async () => {
    const { host } = await open();
    await userEvent.click(screen.getByRole("button", { name: /Our own table/ }));
    await userEvent.click(screen.getByRole("button", { name: "Skip" }));
    await screen.findByText("Question 2 of 2");
    await userEvent.click(screen.getByRole("button", { name: /30 days/ }));
    await userEvent.click(screen.getByRole("button", { name: "Send" }));
    await waitFor(() => expect(host.rpcCalls("submit_agent_answer")).toHaveLength(1));
    expect(host.rpcCalls("submit_agent_answer")[0].params.answers).toEqual({
      "Which retention rule applies?": "30 days",
    });
  });

  it("dismisses when the only picks were skipped", async () => {
    const { host } = await open();
    await userEvent.click(screen.getByRole("button", { name: /Our own table/ }));
    await userEvent.click(screen.getByRole("button", { name: "Skip" }));
    await userEvent.click(screen.getByRole("button", { name: "Skip" }));
    await waitFor(() => expect(host.rpcCalls("submit_agent_answer")).toHaveLength(1));
    expect(host.rpcCalls("submit_agent_answer")[0].params.answers).toEqual({
      __dismissed: "User dismissed the prompt without responding.",
    });
  });

  it("has a Close control inside the dialog", async () => {
    await open();
    await userEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Close" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("takes free text under Something else", async () => {
    const { host } = await open();
    await userEvent.click(screen.getByRole("button", { name: /Something else/ }));
    await userEvent.type(screen.getByRole("textbox", { name: "Your answer" }), "A separate service");
    await userEvent.click(screen.getByRole("button", { name: "Next" }));
    await userEvent.click(screen.getByRole("button", { name: "Skip" }));
    await waitFor(() => expect(host.rpcCalls("submit_agent_answer")).toHaveLength(1));
    expect(host.rpcCalls("submit_agent_answer")[0].params.answers).toEqual({
      "Where should card fingerprints live?": "A separate service",
    });
  });

  it("tells the agent the prompt was dismissed when every question is skipped", async () => {
    const { host } = await open();
    await userEvent.click(screen.getByRole("button", { name: "Skip" }));
    await screen.findByText("Question 2 of 2");
    await userEvent.click(screen.getByRole("button", { name: "Skip" }));
    await waitFor(() => expect(host.rpcCalls("submit_agent_answer")).toHaveLength(1));
    expect(host.rpcCalls("submit_agent_answer")[0].params.answers).toEqual({
      __dismissed: "User dismissed the prompt without responding.",
    });
  });

  it("sends nothing when the sheet is dismissed, and the question stays in the Inbox", async () => {
    const { host } = await open();
    await userEvent.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(host.rpcCalls("submit_agent_answer")).toHaveLength(0);
    expect(screen.getByRole("heading", { name: "Saved payment methods" })).toBeInTheDocument();
  });

  it("keeps the sheet open with the reason when sending fails", async () => {
    const ctx = await setup({
      configure: (h) =>
        h.reply("submit_agent_answer", () => {
          throw "The host said no";
        }),
    });
    ctx.renderUi(ui());
    await heading("Saved payment methods");
    await userEvent.click(screen.getByRole("button", { name: "Answer" }));
    await userEvent.click(screen.getByRole("button", { name: /Our own table/ }));
    await userEvent.click(screen.getByRole("button", { name: "Next" }));
    await userEvent.click(screen.getByRole("button", { name: "Skip" }));
    expect(await screen.findByText("The host said no")).toBeInTheDocument();
    expect(screen.getByRole("dialog")).toBeInTheDocument();
  });
});

describe("the connection", () => {
  it("keeps the feed with 'last updated' when the link drops, and refetches once when it returns", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await heading("Saved payment methods");
    const feeds = () => host.rpcCalls("get_inbox").length;
    const before = feeds();

    act(() => host.drop("saved-1"));
    expect(await screen.findByText("Reconnecting")).toBeInTheDocument();
    expect(screen.getByText(/Last updated/)).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Saved payment methods" })).toBeInTheDocument();
    // Offline, nothing can be answered.
    expect(cardOf("Saved payment methods").querySelector("button:not([disabled]):not([aria-label])")).toBeNull();

    act(() => host.setState("saved-1", { state: "offline", since: Date.now(), attempt: 3, next_retry_at: Date.now() + 1000 }));
    expect(await screen.findByText("Offline")).toBeInTheDocument();
    expect(screen.getByText(/Last updated/)).toBeInTheDocument();
    expect(feeds()).toBe(before);

    act(() => host.reconnect("saved-1"));
    await waitFor(() => expect(feeds()).toBe(before + 1));
    await waitFor(() => expect(screen.queryByText("Offline")).not.toBeInTheDocument());
    expect(inCard("Order history pagination", "Approve")).not.toBeDisabled();
  });

  it("shows connecting, and offers to pair again when the host refuses this phone", async () => {
    const onPairAgain = vi.fn();
    const { host, renderUi } = await setup({ connect: false });
    host.setStateQuietly("saved-1", { state: "connecting" });
    renderUi(ui({ onPairAgain }));
    act(() => host.setState("saved-1", { state: "connecting" }));
    expect(await screen.findByText("Connecting to Studio…")).toBeInTheDocument();

    act(() => host.setState("saved-1", { state: "auth_failed", reason: "rejected" }));
    expect(await screen.findByText("Studio no longer accepts this phone.")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Pair again" }));
    expect(onPairAgain).toHaveBeenCalled();
  });

  it("refetches when the app comes to the foreground", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await heading("Saved payment methods");
    const before = host.rpcCalls("get_inbox").length;
    act(() => host.comeToForeground());
    await waitFor(() => expect(host.rpcCalls("get_inbox").length).toBe(before + 1));
  });
});

describe("section headers and permission cards", () => {
  it("counts in the header, and a command reads inline", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    await heading("Saved payment methods");
    expect(screen.getByRole("heading", { name: "Needs you · 3" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Running · 2" })).toBeInTheDocument();
    expect(cardOf("Rich data blocks").textContent).toContain("wants to run git push");
  });
});

describe("roles", () => {
  it.each([
    ["viewer", { answer: false, plan: false, permission: false }],
    ["collaborator", { answer: true, plan: false, permission: false }],
    ["approver", { answer: true, plan: true, permission: true }],
    ["owner", { answer: true, plan: true, permission: true }],
  ] as const)("a %s sees only the actions its role allows, with no dead buttons", async (role, can) => {
    const { renderUi } = await setup({ role });
    renderUi(ui());
    await heading("Saved payment methods");
    const has = (card: string, button: string) => !!inCard(card, button);
    expect(has("Saved payment methods", "Answer")).toBe(can.answer);
    expect(has("Order history pagination", "Approve")).toBe(can.plan);
    expect(has("Rich data blocks", "Allow once")).toBe(can.permission);
    expect(has("Rich data blocks", "Deny")).toBe(can.permission);
    // Reading the plan is not an approval; it stays.
    expect(has("Order history pagination", "Review plan")).toBe(can.plan);
    const readOnly = [can.answer, can.plan, can.permission].filter((c) => !c).length;
    expect(screen.queryAllByText(/View only/)).toHaveLength(readOnly);
    for (const b of screen.getAllByRole("button")) expect(b).toBeEnabled();
  });

  it("shows every action while the role is not yet known", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    await heading("Saved payment methods");
    expect(inCard("Saved payment methods", "Answer")).toBeTruthy();
    expect(screen.queryByText(/View only/)).not.toBeInTheDocument();
  });
});

describe("optional questions and permission options from the Inbox", () => {
  // The host's literal items (see `src/ops/inbox/tests.rs`), named so the card has a heading.
  const ACP_ITEM = {
    id: "chat-acp:call-1",
    kind: "permission",
    workspace_id: "ws-acp",
    workspace_name: "Gemini push",
    chat_session_id: "chat-acp",
    tool_use_id: "call-1",
    tool_name: "CodexCommandApproval",
    answer_method: "submit_agent_approval",
    waiting_since: 7,
    target: "git push",
    permission_options: [
      { option_id: "always-1", kind: "allow_always" },
      { option_id: "once-1", kind: "allow_once" },
      { option_id: "reject-1", kind: "reject_once" },
    ],
  };
  const OPTIONAL_ITEM = {
    id: "chat-q:q-1",
    kind: "question",
    workspace_id: "ws-q",
    workspace_name: "Release notes",
    chat_session_id: "chat-q",
    tool_use_id: "q-1",
    answer_method: "submit_agent_answer",
    waiting_since: 7,
    questions: [{ question: "Anything else?", header: "Notes", multi_select: false, options: [], optional: true }],
  };

  async function press(button: string, configure?: (host: MockHost) => void) {
    const ctx = await setup({
      configure: (h) => {
        h.setInbox({ needs_you: [ACP_ITEM], running: [] });
        configure?.(h);
      },
    });
    ctx.renderUi(ui());
    await heading("Gemini push");
    await userEvent.click(inCard("Gemini push", button));
    await waitFor(() => expect(ctx.host.rpcCalls("submit_agent_approval")).toHaveLength(1));
    return { ...ctx, params: ctx.host.rpcCalls("submit_agent_approval")[0].params };
  }

  it("Allow once sends the allow-once option id, as the chat does", async () => {
    const { params } = await press("Allow once");
    expect(params).toMatchObject({ chat_session_id: "chat-acp", tool_use_id: "call-1", approved: true, option_id: "once-1" });
  });

  /** The Inbox with one ACP item offering `options`, before anything is pressed. */
  async function show(options: unknown[]) {
    const item = { ...ACP_ITEM, permission_options: options };
    const ctx = await setup({ configure: (h) => h.setInbox({ needs_you: [item], running: [] }) });
    ctx.renderUi(ui());
    await heading("Gemini push");
    return ctx;
  }

  it("answers a permission asked as a question with the option chosen", async () => {
    const options = [{ label: "Go", description: "a", option_id: "a", kind: "allow_always" }];
    const item = { ...OPTIONAL_ITEM, questions: [{ question: "Go on?", options }] };
    const { host, renderUi } = await setup({ configure: (h) => h.setInbox({ needs_you: [item], running: [] }) });
    renderUi(ui());
    await heading("Release notes");
    await userEvent.click(screen.getByRole("button", { name: "Answer" }));
    await userEvent.click(await screen.findByRole("button", { name: /^Always allow: Go/ }));
    await userEvent.click(screen.getByRole("button", { name: "Send" }));
    await waitFor(() => expect(host.rpcCalls("submit_agent_answer")).toHaveLength(1));
    expect(host.rpcCalls("submit_agent_answer")[0].params).toEqual({
      chat_session_id: "chat-q",
      tool_use_id: "q-1",
      answers: { "Go on?": "Go" },
      option_id: "a",
    });
  });

  it("offers lasting options in our words first, and no Allow once, when nothing allows once", async () => {
    const { host } = await show([
      { option_id: "always-1", kind: "allow_always", name: "Allow once" },
      { option_id: "odd-1", kind: "", name: "Go on" },
      { option_id: "reject-1", kind: "reject_once" },
    ]);
    expect(screen.queryByRole("button", { name: "Allow once" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "May cover later requests: Go on" })).toBeInTheDocument();
    expect(screen.getByText(/no one-time approval/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Always allow: Allow once" }));
    await waitFor(() => expect(host.rpcCalls("submit_agent_approval")).toHaveLength(1));
    expect(host.rpcCalls("submit_agent_approval")[0].params).toMatchObject({ approved: true, option_id: "always-1" });
  });

  it("an older host sends no names, so an option is called what it grants", async () => {
    await show([ACP_ITEM.permission_options[0]]);
    expect(screen.getByRole("button", { name: "Always allow" })).toBeInTheDocument();
  });

  it("offers only Deny when the agent offers no options", async () => {
    await show([]);
    expect(screen.getByText(/no option to approve/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Deny" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /allow/i })).not.toBeInTheDocument();
  });

  it("Deny sends no option id", async () => {
    const { params } = await press("Deny");
    expect(params).toMatchObject({ approved: false });
    expect("option_id" in params).toBe(false);
  });

  it("an item answered elsewhere is still dropped with a note, after one call", async () => {
    const { host } = await press("Allow once", (h) =>
      h.reply("submit_agent_approval", () => {
        throw "No pending permission request for tool_use_id call-1 (pending: [])";
      }),
    );
    expect(await screen.findByText("That was already answered somewhere else.")).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Gemini push" })).not.toBeInTheDocument();
    expect(host.rpcCalls("submit_agent_approval")).toHaveLength(1);
  });

  it("an optional question can be sent empty, with an empty string, as from the chat", async () => {
    const { host, renderUi } = await setup({ configure: (h) => h.setInbox({ needs_you: [OPTIONAL_ITEM], running: [] }) });
    renderUi(ui());
    await heading("Release notes");
    await userEvent.click(screen.getByRole("button", { name: "Answer" }));
    expect(await screen.findByText("Optional")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Send" }));
    await waitFor(() => expect(host.rpcCalls("submit_agent_answer")).toHaveLength(1));
    expect(host.rpcCalls("submit_agent_answer")[0].params).toEqual({
      chat_session_id: "chat-q",
      tool_use_id: "q-1",
      answers: { "Anything else?": "" },
    });
  });
});
