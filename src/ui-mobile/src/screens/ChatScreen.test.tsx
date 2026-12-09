import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { chatSnapshot } from "../dev/fixtures";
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
    expect(await screen.findByText("seed-shop · fix/webhook-sig · +84 −12")).toBeInTheDocument();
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

