import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { ACP_PERMISSION_OPTIONS, chatSnapshot, optionalQuestionSnapshot } from "../dev/fixtures";
import { forgetSessions, rememberSession } from "../chat/sessionSettings";
import { MACHINE, setup } from "../test/harness";
import { ChatScreen } from "./ChatScreen";

function ui(overrides: Partial<Parameters<typeof ChatScreen>[0]> = {}) {
  return (
    <ChatScreen
      machine={MACHINE}
      chatSessionId="chat-1"
      workspaceId="ws-1"
      title="Saved payment methods"
      onBack={vi.fn()}
      onReviewPlan={vi.fn()}
      onPairAgain={vi.fn()}
      {...overrides}
    />
  );
}

const FIRST = "Where should we keep card fingerprints?";

describe("the conversation", () => {
  it("shows the header, one line per tool call, one card for the subagents and the pending question", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    expect(await screen.findByText(FIRST)).toBeInTheDocument();
    expect(await screen.findByText("Saved payment methods · feat/saved-cards · +78 −5")).toBeInTheDocument();
    for (const name of ["Grep", "Read", "Edit"]) expect(screen.getByText(name)).toBeInTheDocument();
    expect(screen.getByText("2 agents")).toBeInTheDocument();
    expect(screen.getByText("1 running")).toBeInTheDocument();
    expect(screen.getByText("Sonnet 5.5")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Answer" })).toBeInTheDocument();
  });

  it("shows a loading state, then an error with a retry when the snapshot fails", async () => {
    let fail = true;
    const { renderUi } = await setup({
      configure: (h) =>
        h.reply("get_chat_snapshot", () => {
          if (fail) throw "Session not found";
          return chatSnapshot();
        }),
    });
    renderUi(ui());
    expect(await screen.findByText("The chat did not load")).toBeInTheDocument();
    fail = false;
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText(FIRST)).toBeInTheDocument();
  });

  it("recovers after a resume with get_chat_snapshot: no duplicate messages, the question is not lost", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText(FIRST);
    const snapshots = () => host.rpcCalls("get_chat_snapshot").length;
    const before = snapshots();

    act(() => host.drop("saved-1"));
    expect(await screen.findByText("Reconnecting")).toBeInTheDocument();
    // What was on screen is kept while the link is down.
    expect(screen.getByText(FIRST)).toBeInTheDocument();
    act(() => host.reconnect("saved-1"));

    await waitFor(() => expect(snapshots()).toBeGreaterThan(before));
    await waitFor(() => expect(screen.queryByText("Reconnecting")).not.toBeInTheDocument());
    expect(screen.getAllByText(FIRST)).toHaveLength(1);
    expect(screen.getAllByRole("button", { name: "Answer" })).toHaveLength(1);
    expect(screen.getAllByText("2 agents")).toHaveLength(1);
  });

  it("replaces the screen with the new snapshot after a resume: new message, answered question gone, new question, stale live rows dropped", async () => {
    const { host, renderUi } = await setup({
      configure: (h) =>
        h.reply("get_chat_snapshot", () => {
          const s = chatSnapshot();
          return { ...s, session: { ...s.session, agent_status: "Running" } };
        }),
    });
    renderUi(ui());
    await screen.findByText(FIRST);
    // Before the drop: a live tool row, and the first question is pending.
    act(() =>
      host.emit("agent-stream", {
        connection_id: "saved-1",
        payload: {
          workspace_id: "ws-1",
          session_id: "chat-1",
          event: { Stream: { type: "assistant", message: { content: [{ type: "tool_use", id: "live-1", name: "Bash", input: { command: "npm test" } }] } } },
        },
      }),
    );
    expect(await screen.findByText("npm test")).toBeInTheDocument();
    expect(screen.getByText("Where should card fingerprints live?")).toBeInTheDocument();

    act(() => host.drop("saved-1"));
    expect(await screen.findByText("Reconnecting")).toBeInTheDocument();
    // While the link is down the host moves on: a new message, the old question answered elsewhere, a new one asked.
    host.reply("get_chat_snapshot", () => {
      const s = chatSnapshot();
      return {
        ...s,
        session: { ...s.session, agent_status: "Running" },
        messages: [
          ...s.messages,
          { id: "m3", workspace_id: "ws-1", chat_session_id: "chat-1", role: "Assistant", content: "Going with our own table.", created_at: "2026-12-09T09:05:00Z" },
        ],
        pending_controls: [
          {
            tool_use_id: "tool-q2",
            tool_name: "AskUserQuestion",
            kind: "ask_user_question",
            input: { questions: [{ question: "Which region should the table live in?", header: "Region", multiSelect: false, options: [{ label: "eu-west", description: "" }] }] },
          },
        ],
      };
    });
    act(() => host.reconnect("saved-1"));

    expect(await screen.findByText("Going with our own table.")).toBeInTheDocument();
    expect(screen.getByText("Which region should the table live in?")).toBeInTheDocument();
    expect(screen.queryByText("Where should card fingerprints live?")).not.toBeInTheDocument();
    expect(screen.queryByText("npm test")).not.toBeInTheDocument();
    expect(screen.getAllByText(FIRST)).toHaveLength(1);
    expect(screen.getAllByText("Going with our own table.")).toHaveLength(1);
    expect(screen.getAllByRole("button", { name: "Answer" })).toHaveLength(1);
  });

  it("does not add a prompt twice when the event repeats what the snapshot already holds", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByRole("button", { name: "Answer" });
    act(() =>
      host.emit("agent-permission-prompt", {
        connection_id: "saved-1",
        payload: {
          workspace_id: "ws-1",
          chat_session_id: "chat-1",
          tool_use_id: "tool-q",
          tool_name: "AskUserQuestion",
          request_id: "r1",
          input: { questions: [] },
        },
      }),
    );
    expect(screen.getAllByRole("button", { name: "Answer" })).toHaveLength(1);
  });
});

describe("the live stream", () => {
  it("shows the draft as it arrives, then the persisted turn replaces it", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText(FIRST);
    const event = (message: unknown) =>
      act(() =>
        host.emit("agent-stream", {
          connection_id: "saved-1",
          payload: { workspace_id: "ws-1", session_id: "chat-1", event: { Stream: message } },
        }),
      );
    event({ type: "assistant", message: { content: [{ type: "tool_use", id: "live-1", name: "Bash", input: { command: "npm test" } }] } });
    expect(await screen.findByText("npm test")).toBeInTheDocument();
    event({ type: "assistant", message: { content: [{ type: "text", text: "Running the tests now." }] } });
    expect(screen.getByText("Running the tests now.")).toBeInTheDocument();
    // A later event carries the whole text again: it replaces, never appends.
    event({ type: "assistant", message: { content: [{ type: "text", text: "Running the tests now. All green." }] } });
    expect(screen.queryByText("Running the tests now.")).not.toBeInTheDocument();
    expect(screen.getByText("Running the tests now. All green.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Stop agent" })).toBeInTheDocument();

    host.reply("get_chat_snapshot", () => chatSnapshot());
    event({ type: "result" });
    await waitFor(() => expect(screen.queryByText("Running the tests now. All green.")).not.toBeInTheDocument());
    expect(screen.queryByText("npm test")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Send message" })).toBeInTheDocument();
  });

  it("ignores another chat's events", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText(FIRST);
    act(() =>
      host.emit("agent-stream", {
        connection_id: "saved-1",
        payload: {
          workspace_id: "ws-1",
          session_id: "chat-other",
          event: { Stream: { type: "assistant", message: { content: [{ type: "text", text: "not for this chat" }] } } },
        },
      }),
    );
    expect(screen.queryByText("not for this chat")).not.toBeInTheDocument();
  });
});

describe("the composer", () => {
  it("sends with a message id, shows the message once, and the snapshot's copy replaces it", async () => {
    const stored: { id: string; content: string }[] = [];
    const { host, renderUi } = await setup({
      configure: (h) => {
        h.reply("send_chat_message", (p) => {
          stored.push({ id: String(p.message_id), content: String(p.content) });
          return null;
        });
        h.reply("get_chat_snapshot", () => {
          const base = chatSnapshot();
          return {
            ...base,
            messages: [
              ...base.messages,
              ...stored.map((m) => ({ ...base.messages[0], id: m.id, content: m.content })),
            ],
          };
        });
      },
    });
    renderUi(ui());
    await screen.findByText(FIRST);
    await userEvent.type(screen.getByRole("textbox", { name: "Message" }), "Use the vault{Enter}");
    await waitFor(() => expect(host.rpcCalls("send_chat_message")).toHaveLength(1));
    const [call] = host.rpcCalls("send_chat_message");
    expect(call.params).toMatchObject({ chat_session_id: "chat-1", content: "Use the vault" });
    expect(typeof call.params.message_id).toBe("string");
    expect(screen.getAllByText("Use the vault")).toHaveLength(1);

    // The snapshot after a resume holds the same message id: still one copy.
    act(() => host.drop("saved-1"));
    act(() => host.reconnect("saved-1"));
    await waitFor(() => expect(host.rpcCalls("get_chat_snapshot").length).toBeGreaterThan(1));
    expect(screen.getAllByText("Use the vault")).toHaveLength(1);
  });

  it("restores the text and says why when a send fails", async () => {
    const { renderUi } = await setup({
      configure: (h) =>
        h.reply("send_chat_message", () => {
          throw "Session is busy";
        }),
    });
    renderUi(ui());
    await screen.findByText(FIRST);
    await userEvent.type(screen.getByRole("textbox", { name: "Message" }), "Hello{Enter}");
    expect(await screen.findByText("Session is busy")).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Message" })).toHaveValue("Hello");
    expect(screen.queryByText("Hello", { selector: "p" })).not.toBeInTheDocument();
  });

  it("turns Send into Stop while an agent runs, and Stop calls stop_agent", async () => {
    const { host, renderUi } = await setup({
      configure: (h) =>
        h.reply("get_chat_snapshot", () => {
          const s = chatSnapshot();
          return { ...s, session: { ...s.session, agent_status: "Running" } };
        }),
    });
    renderUi(ui());
    await userEvent.click(await screen.findByRole("button", { name: "Stop agent" }));
    expect(host.rpcCalls("stop_agent")[0].params).toEqual({ chat_session_id: "chat-1" });
  });

  it("sends plan mode when the plan chip is on", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText(FIRST);
    await userEvent.click(screen.getByRole("button", { name: "Plan off" }));
    expect(screen.getByRole("button", { name: "Plan on" })).toBeInTheDocument();
    await userEvent.type(screen.getByRole("textbox", { name: "Message" }), "Plan it{Enter}");
    await waitFor(() => expect(host.rpcCalls("send_chat_message")).toHaveLength(1));
    expect(host.rpcCalls("send_chat_message")[0].params.plan_mode).toBe(true);
  });

  it("reads Plan off and Default model for a session the phone does not know, which is what the host applies, and sends neither", async () => {
    forgetSessions();
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText(FIRST);
    expect(screen.getByRole("button", { name: "Plan off" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Default model" })).toBeInTheDocument();
    await userEvent.type(screen.getByRole("textbox", { name: "Message" }), "Hi{Enter}");
    await waitFor(() => expect(host.rpcCalls("send_chat_message")).toHaveLength(1));
    const params = host.rpcCalls("send_chat_message")[0].params;
    expect(params).not.toHaveProperty("plan_mode");
    expect(params).not.toHaveProperty("model");
  });

  it("shows the plan mode and model the phone started the session with, and keeps sending them", async () => {
    forgetSessions();
    rememberSession(MACHINE.id, "chat-1", { plan: true, model: { backend_id: "anthropic", model: "haiku", label: "Haiku 5.5 · Claude Code" } });
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText(FIRST);
    expect(screen.getByRole("button", { name: "Plan on" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Haiku 5.5 · Claude Code" })).toBeInTheDocument();
    await userEvent.type(screen.getByRole("textbox", { name: "Message" }), "Next{Enter}");
    await waitFor(() => expect(host.rpcCalls("send_chat_message")).toHaveLength(1));
    expect(host.rpcCalls("send_chat_message")[0].params).toMatchObject({ plan_mode: true, model: "haiku", backend_id: "anthropic" });
  });

  it("lists the Claude Code models first in the model sheet, as New task does", async () => {
    forgetSessions();
    const { renderUi } = await setup();
    renderUi(ui());
    await screen.findByText(FIRST);
    await userEvent.click(await screen.findByRole("button", { name: "Default model" }));
    const list = await within(screen.getByRole("dialog")).findByRole("list", { name: "Model" });
    await waitFor(() => expect(within(list).getAllByRole("listitem").length).toBeGreaterThan(4));
    expect(within(list).getAllByRole("listitem")[0]).toHaveTextContent("Default model");
    expect(within(list).getAllByRole("listitem").slice(1, 5).map((li) => li.textContent)).toEqual([
      "Opus 5.6 · Claude Code",
      "Sonnet 5.6 · Claude Code",
      "Haiku 5.5 · Claude Code",
      "Fable 5.2 · Claude Code",
    ]);
  });

  it("cannot send while the link is down", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText(FIRST);
    act(() => host.setState("saved-1", { state: "offline", since: Date.now(), attempt: 1, next_retry_at: Date.now() + 1000 }));
    await screen.findByText("Offline");
    expect(screen.getByRole("textbox", { name: "Message" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
  });
});

describe("prompts in the chat", () => {
  it("answers the question from the chat with the answers keyed by question text", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await userEvent.click(await screen.findByRole("button", { name: "Answer" }));
    await userEvent.click(await screen.findByRole("button", { name: /Provider vault metadata/ }));
    await userEvent.click(screen.getByRole("button", { name: "Next" }));
    await userEvent.click(screen.getByRole("button", { name: "Skip" }));
    await waitFor(() => expect(host.rpcCalls("submit_agent_answer")).toHaveLength(1));
    expect(host.rpcCalls("submit_agent_answer")[0].params).toMatchObject({
      chat_session_id: "chat-1",
      tool_use_id: "tool-q",
      answers: { "Where should card fingerprints live?": "Provider vault metadata" },
    });
    await waitFor(() => expect(screen.queryByRole("button", { name: "Answer" })).not.toBeInTheDocument());
  });

  it("shows a permission prompt that arrives live, and Allow once approves it", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText(FIRST);
    act(() =>
      host.emit("agent-permission-prompt", {
        connection_id: "saved-1",
        payload: {
          workspace_id: "ws-1",
          chat_session_id: "chat-1",
          tool_use_id: "tool-bash",
          tool_name: "Bash",
          request_id: "r2",
          input: { command: "git push" },
        },
      }),
    );
    const allow = await screen.findByRole("button", { name: "Allow once" });
    expect(within(allow.closest("article") as HTMLElement).getByText("git push")).toBeInTheDocument();
    await userEvent.click(allow);
    await waitFor(() => expect(host.rpcCalls("submit_agent_approval")).toHaveLength(1));
    expect(host.rpcCalls("submit_agent_approval")[0].params).toMatchObject({ tool_use_id: "tool-bash", approved: true });
  });
});


describe("what a chat shows", () => {
  it("names a search by its pattern, not the folder it looked in", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    await screen.findByText(FIRST);
    expect(screen.getByText("fingerprint")).toBeInTheDocument();
    expect(screen.queryByText("src/")).not.toBeInTheDocument();
  });

  it("shows the running glyph in the header while an agent runs, and a command prompt reads inline", async () => {
    const { host, renderUi } = await setup({
      configure: (h) =>
        h.reply("get_chat_snapshot", () => {
          const s = chatSnapshot();
          return { ...s, session: { ...s.session, agent_status: "Running" } };
        }),
    });
    renderUi(ui());
    await screen.findByText(FIRST);
    expect(within(screen.getByRole("banner")).getByRole("img", { name: "Agent running" })).toBeInTheDocument();
    act(() =>
      host.emit("agent-permission-prompt", {
        connection_id: "saved-1",
        payload: { workspace_id: "ws-1", chat_session_id: "chat-1", tool_use_id: "tool-bash", tool_name: "Bash", request_id: "r2", input: { command: "git push" } },
      }),
    );
    const card = (await screen.findByRole("button", { name: "Allow once" })).closest("article") as HTMLElement;
    expect(card.textContent).toContain("wants to run git push");
  });

  it("opened while offline shows an offline state with a retry, not a loading state", async () => {
    const { host, renderUi } = await setup({ connect: false });
    act(() => host.setState("saved-1", { state: "offline", since: Date.now(), attempt: 1, next_retry_at: Date.now() + 1000 }));
    renderUi(ui());
    expect(await screen.findByText("Not connected")).toBeInTheDocument();
    expect(screen.queryByText("Loading the chat")).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(host.calls.some((c) => c.command === "resume_connections")).toBe(true);
  });
});

describe("the Send to Stop swap", () => {
  it("ignores a second tap right after Send, then Stop works", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    try {
      const { host, renderUi } = await setup();
      renderUi(ui());
      await screen.findByText(FIRST);
      await userEvent.type(screen.getByRole("textbox", { name: "Message" }), "Go{Enter}");
      const stop = await screen.findByRole("button", { name: "Stop agent" });
      await userEvent.click(stop); // the double tap's second tap
      expect(host.rpcCalls("stop_agent")).toHaveLength(0);
      vi.setSystemTime(Date.now() + 1000);
      await userEvent.click(screen.getByRole("button", { name: "Stop agent" }));
      await waitFor(() => expect(host.rpcCalls("stop_agent")).toHaveLength(1));
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("held tool requests", () => {
  const held = (tool_name: string, input: Record<string, unknown>) => ({
    connection_id: "saved-1",
    payload: { workspace_id: "ws-1", chat_session_id: "chat-1", tool_use_id: "tool-held", tool_name, request_id: "r9", input },
  });

  it("shows all of what an MCP tool asks for, not only its path", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText(FIRST);
    act(() => host.emit("agent-permission-prompt", held("mcp__db__query", { path: "main.db", sql: "DROP TABLE t", subagent_run_id: "run-1" })));
    const card = (await screen.findByRole("button", { name: "Allow once" })).closest("article") as HTMLElement;
    expect(card.textContent).toContain("mcp__db__query");
    expect(card.textContent).toContain("main.db");
    expect(card.textContent).toContain("DROP TABLE t");
    expect(card.textContent).not.toContain("subagent_run_id");
  });

  it("takes the card down when it is answered elsewhere, and only that card", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText(FIRST);
    act(() => host.emit("agent-permission-prompt", held("Bash", { command: "git push" })));
    await screen.findByText("git push");
    const resolved = (chat_session_id: string) =>
      act(() => host.emit("subagent-control-resolved", { connection_id: "saved-1", payload: { chat_session_id, tool_use_id: "tool-held" } }));
    resolved("another-chat");
    expect(screen.getByText("git push")).toBeInTheDocument();
    resolved("chat-1");
    expect(screen.queryByText("git push")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Answer" })).toBeInTheDocument();
  });
});

describe("roles", () => {
  const prompt = () => ({
    workspace_id: "ws-1",
    chat_session_id: "chat-1",
    tool_use_id: "tool-bash",
    tool_name: "Bash",
    request_id: "r2",
    input: { command: "git push" },
  });

  it.each([
    ["viewer", false, false],
    ["collaborator", true, false],
    ["approver", true, true],
  ] as const)("a %s can answer: %s, approve: %s", async (role, canAnswer, canApprove) => {
    const { host, renderUi } = await setup({ role });
    renderUi(ui());
    await screen.findByText(FIRST);
    act(() => host.emit("agent-permission-prompt", { connection_id: "saved-1", payload: prompt() }));
    await screen.findByText(/git push/);
    expect(!!screen.queryByRole("button", { name: "Answer" })).toBe(canAnswer);
    expect(!!screen.queryByRole("button", { name: "Allow once" })).toBe(canApprove);
    expect(!!screen.queryByRole("button", { name: "Deny" })).toBe(canApprove);
    expect(screen.queryAllByText(/View only/)).toHaveLength(canAnswer && canApprove ? 0 : canAnswer || canApprove ? 1 : 2);
  });
});

describe("optional questions and permission options in the chat", () => {
  it("answers an optional follow-up left empty with an empty string, as the desktop does", async () => {
    const { host, renderUi } = await setup({ configure: (h) => h.reply("get_chat_snapshot", () => optionalQuestionSnapshot()) });
    renderUi(ui());
    await userEvent.click(await screen.findByRole("button", { name: "Answer" }));
    await userEvent.click(await screen.findByRole("button", { name: /Provider vault metadata/ }));
    await userEvent.click(screen.getByRole("button", { name: "Next" }));
    expect(screen.getByText("Optional")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Send" }));
    await waitFor(() => expect(host.rpcCalls("submit_agent_answer")).toHaveLength(1));
    expect(host.rpcCalls("submit_agent_answer")[0].params).toEqual({
      chat_session_id: "chat-1",
      tool_use_id: "tool-q",
      answers: { "Where should card fingerprints live?": "Provider vault metadata", "Anything else we should know?": "" },
    });
  });

  const promptWith = (input: Record<string, unknown>) => ({
    workspace_id: "ws-1",
    chat_session_id: "chat-1",
    tool_use_id: "tool-acp",
    tool_name: "Bash",
    request_id: "r3",
    input,
  });

  async function allowWith(input: Record<string, unknown>, button: string) {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText(FIRST);
    act(() => host.emit("agent-permission-prompt", { connection_id: "saved-1", payload: promptWith(input) }));
    await userEvent.click(await screen.findByRole("button", { name: button }));
    await waitFor(() => expect(host.rpcCalls("submit_agent_approval")).toHaveLength(1));
    return host.rpcCalls("submit_agent_approval")[0].params;
  }

  it("Allow once sends the allow-once option id when the host offers allow once and allow always", async () => {
    const params = await allowWith({ command: "git push", acpOptions: ACP_PERMISSION_OPTIONS }, "Allow once");
    expect(params).toEqual({ chat_session_id: "chat-1", tool_use_id: "tool-acp", approved: true, option_id: "allow-once-id" });
  });

  it("Allow once sends the allow-once id whatever order the host lists the options in, and does not depend on option names", async () => {
    const [once, always, reject] = ACP_PERMISSION_OPTIONS;
    const params = await allowWith(
      { command: "git push", acpOptions: [always, reject, { ...once, name: "Allow" }] },
      "Allow once",
    );
    expect(params).toEqual({ chat_session_id: "chat-1", tool_use_id: "tool-acp", approved: true, option_id: "allow-once-id" });
  });

  it("Allow once sends the allow-once id when its kind differs in case", async () => {
    const [once, always] = ACP_PERMISSION_OPTIONS;
    const params = await allowWith({ command: "git push", acpOptions: [always, { ...once, kind: "Allow_Once" }] }, "Allow once");
    expect(params).toEqual({ chat_session_id: "chat-1", tool_use_id: "tool-acp", approved: true, option_id: "allow-once-id" });
  });

  it("Allow once sends no option id when the host offers only allow once", async () => {
    const params = await allowWith({ command: "git push", acpOptions: [ACP_PERMISSION_OPTIONS[0], ACP_PERMISSION_OPTIONS[2]] }, "Allow once");
    expect(params).toEqual({ chat_session_id: "chat-1", tool_use_id: "tool-acp", approved: true });
  });

  /** The chat with a permission prompt, before anything is pressed. */
  async function show(input: Record<string, unknown>) {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText(FIRST);
    act(() => host.emit("agent-permission-prompt", { connection_id: "saved-1", payload: promptWith(input) }));
    await screen.findByRole("button", { name: "Deny" });
    return host;
  }

  it("offers a lasting option in our words first, and no Allow once, when nothing allows once", async () => {
    const [, always, reject] = ACP_PERMISSION_OPTIONS;
    const host = await show({ command: "git push", acpOptions: [{ ...always, name: "Allow once" }, reject] });
    expect(screen.queryByRole("button", { name: "Allow once" })).not.toBeInTheDocument();
    expect(screen.getByText(/no one-time approval/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Always allow: Allow once" }));
    await waitFor(() => expect(host.rpcCalls("submit_agent_approval")).toHaveLength(1));
    const { params } = host.rpcCalls("submit_agent_approval")[0];
    expect(params).toEqual({ chat_session_id: "chat-1", tool_use_id: "tool-acp", approved: true, option_id: always.optionId });
  });

  it.each([
    ["only options that refuse", { acpOptions: [ACP_PERMISSION_OPTIONS[2]] }],
    ["no options at all", { acpMethod: "session/request_permission" }],
  ])("offers only Deny for %s", async (_, input) => {
    await show({ command: "git push", ...input });
    expect(screen.getByText(/no option to approve/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /allow/i })).not.toBeInTheDocument();
  });

  it("Allow once sends no option id for an agent without options of its own", async () => {
    const params = await allowWith({ command: "git push" }, "Allow once");
    expect(params).toEqual({ chat_session_id: "chat-1", tool_use_id: "tool-acp", approved: true });
  });

  it("answers a permission asked as a question with the option chosen", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText(FIRST);
    const options = [{ label: "Go", description: "a", optionId: "a", kind: "allow_always" }];
    const payload = { ...promptWith({ acpMethod: "session/request_permission", questions: [{ question: "Go on?", options }] }), tool_name: "AskUserQuestion" };
    act(() => host.emit("agent-permission-prompt", { connection_id: "saved-1", payload }));
    await userEvent.click((await screen.findAllByRole("button", { name: "Answer" })).at(-1)!);
    await userEvent.click(await screen.findByRole("button", { name: /^Always allow: Go/ }));
    await userEvent.click(screen.getByRole("button", { name: "Send" }));
    await waitFor(() => expect(host.rpcCalls("submit_agent_answer")).toHaveLength(1));
    expect(host.rpcCalls("submit_agent_answer")[0].params).toEqual({
      chat_session_id: "chat-1",
      tool_use_id: "tool-acp",
      answers: { "Go on?": "Go" },
      option_id: "a",
    });
  });

  it("Deny never sends an option id", async () => {
    const params = await allowWith({ command: "git push", acpOptions: ACP_PERMISSION_OPTIONS }, "Deny");
    expect(params).toEqual({ chat_session_id: "chat-1", tool_use_id: "tool-acp", approved: false });
  });
});
