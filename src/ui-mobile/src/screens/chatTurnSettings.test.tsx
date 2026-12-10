import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { forgetSessions, rememberSession } from "../chat/sessionSettings";
import { chatSnapshot, planSnapshot } from "../dev/fixtures";
import type { MockHost } from "../client/mockHost";
import { MACHINE, setup } from "../test/harness";
import { ChatScreen } from "./ChatScreen";

// The chips follow the session's plan mode and model as the host reports them
// (`turn_settings` in `get_chat_snapshot`), and a plain message sends them back,
// so it keeps the session's settings instead of resetting them.

const CHAT = "chat-1";
const chat = () => (
  <ChatScreen machine={MACHINE} chatSessionId={CHAT} workspaceId="ws-1" title="Saved payment methods" onBack={vi.fn()} onReviewPlan={vi.fn()} onPairAgain={vi.fn()} />
);
const NEXT = { chat_session_id: CHAT, content: "Go ahead", message_id: expect.any(String), permission_level: "full" };
const PLAN_ON_HAIKU = { plan_mode: true, model: "haiku", backend_id: "anthropic" };

/** Answer `get_chat_snapshot` with `turn_settings()` (absent when it returns undefined). */
function reports(host: MockHost, turnSettings: () => unknown, base: () => Record<string, unknown> = chatSnapshot) {
  host.reply("get_chat_snapshot", () => {
    const ts = turnSettings();
    return ts === undefined ? base() : { ...base(), turn_settings: ts };
  });
}

async function send(host: MockHost, n = 1) {
  await userEvent.type(await screen.findByRole("textbox", { name: "Message" }), "Go ahead{Enter}");
  await waitFor(() => expect(host.rpcCalls("send_chat_message")).toHaveLength(n), { timeout: 4000 });
  return host.rpcCalls("send_chat_message")[n - 1].params;
}

beforeEach(() => forgetSessions());

describe("a newer host reports the session's settings", () => {
  it("a session in plan mode on Haiku: the chips show it and a plain message keeps it", async () => {
    const { host, renderUi } = await setup({ configure: (h) => reports(h, () => PLAN_ON_HAIKU) });
    renderUi(chat());
    expect(await screen.findByRole("button", { name: "Plan on" })).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Haiku 4.5 · Claude Code" })).toBeInTheDocument();
    expect(await send(host)).toEqual({ ...NEXT, plan_mode: true, model: "haiku", backend_id: "anthropic" });
  });

  it("wins over what the phone remembers when it is newer (a plan approved on the desktop)", async () => {
    rememberSession(MACHINE.id, CHAT, { plan: true });
    const { host, renderUi } = await setup({ configure: (h) => reports(h, () => ({ plan_mode: false, model: null })) });
    renderUi(chat());
    expect(await screen.findByRole("button", { name: "Plan off" })).toBeInTheDocument();
    expect(await send(host)).toEqual(NEXT);
  });

  it("after a plan is approved in the chat, the host's report turns the chip off and the next message is not in plan mode", async () => {
    let approved = false;
    const { host, renderUi } = await setup({
      configure: (h) => {
        reports(h, () => ({ ...PLAN_ON_HAIKU, plan_mode: !approved }), () => (approved ? chatSnapshot() : planSnapshot()));
        h.reply("submit_plan_approval", () => {
          approved = true;
          return null;
        });
      },
    });
    renderUi(<ChatScreen machine={MACHINE} chatSessionId="chat-2" workspaceId="ws-1" title="Order history pagination" onBack={vi.fn()} onReviewPlan={vi.fn()} onPairAgain={vi.fn()} />);
    expect(await screen.findByRole("button", { name: "Plan on" })).toBeInTheDocument();
    await userEvent.click(await screen.findByRole("button", { name: "Approve" }));
    expect(await screen.findByRole("button", { name: "Plan off" })).toBeInTheDocument();
    await userEvent.type(screen.getByRole("textbox", { name: "Message" }), "Go ahead{Enter}");
    await waitFor(() => expect(host.rpcCalls("send_chat_message")).toHaveLength(1));
    expect(host.rpcCalls("send_chat_message")[0].params).toEqual({
      chat_session_id: "chat-2",
      content: "Go ahead",
      message_id: expect.any(String),
      permission_level: "full",
      model: "haiku",
      backend_id: "anthropic",
    });
  });

  it("a choice made on the desktop since the last report reaches the send (re-read before sending)", async () => {
    let ts: unknown = { plan_mode: false, model: null };
    const { host, renderUi } = await setup({ configure: (h) => reports(h, () => ts) });
    renderUi(chat());
    expect(await screen.findByRole("button", { name: "Plan off" })).toBeInTheDocument();
    ts = PLAN_ON_HAIKU;
    expect(await send(host)).toEqual({ ...NEXT, plan_mode: true, model: "haiku", backend_id: "anthropic" });
    expect(screen.getByRole("button", { name: "Plan on" })).toBeInTheDocument();
  });

  it("a chip changed but not sent survives a report that brings nothing new", async () => {
    const { host, renderUi } = await setup({ configure: (h) => reports(h, () => PLAN_ON_HAIKU) });
    renderUi(chat());
    await userEvent.click(await screen.findByRole("button", { name: "Plan on" }));
    expect(screen.getByRole("button", { name: "Plan off" })).toBeInTheDocument();
    expect(await send(host)).toEqual({ ...NEXT, model: "haiku", backend_id: "anthropic" });
  });

  it("a re-read that hangs or fails does not block the send: it goes with what the chips show", async () => {
    const { host, renderUi } = await setup({ configure: (h) => reports(h, () => PLAN_ON_HAIKU) });
    renderUi(chat());
    expect(await screen.findByRole("button", { name: "Plan on" })).toBeInTheDocument();
    host.hold("get_chat_snapshot");
    expect(await send(host)).toEqual({ ...NEXT, plan_mode: true, model: "haiku", backend_id: "anthropic" });
    expect(screen.getByRole("button", { name: "Plan on" })).toBeInTheDocument();

    host.release("get_chat_snapshot");
    host.reply("get_chat_snapshot", () => {
      throw "Session not found";
    });
    expect(await send(host, 2)).toEqual({ ...NEXT, plan_mode: true, model: "haiku", backend_id: "anthropic" });
  });
});

describe("the review's three cases", () => {
  it("nothing remembered, the host reports Plan off on Haiku: the message keeps Haiku", async () => {
    const { host, renderUi } = await setup({ configure: (h) => reports(h, () => ({ plan_mode: false, model: "haiku", backend_id: "anthropic" })) });
    renderUi(chat());
    expect(await screen.findByRole("button", { name: "Haiku 4.5 · Claude Code" })).toBeInTheDocument();
    expect(await send(host)).toEqual({ ...NEXT, model: "haiku", backend_id: "anthropic" });
  });

  it("a Codex session is sent back on Codex, unchanged, also when the phone remembers the default", async () => {
    rememberSession(MACHINE.id, CHAT, { plan: false, model: null });
    const { host, renderUi } = await setup({ configure: (h) => reports(h, () => ({ plan_mode: false, model: "gpt-6.2-sol", backend_id: "codex" })) });
    renderUi(chat());
    expect(await screen.findByRole("button", { name: "GPT-6.2 Sol · Codex" })).toBeInTheDocument();
    expect(await send(host)).toEqual({ ...NEXT, model: "gpt-6.2-sol", backend_id: "codex" });
  });

  it("a tapped Plan on stays when the desktop picks another model before the send", async () => {
    let ts: unknown = { plan_mode: false, model: "haiku", backend_id: "anthropic" };
    const { host, renderUi } = await setup({ configure: (h) => reports(h, () => ts) });
    renderUi(chat());
    await userEvent.click(await screen.findByRole("button", { name: "Plan off" }));
    ts = { plan_mode: false, model: "gpt-6.2-sol", backend_id: "codex" };
    expect(await send(host)).toEqual({ ...NEXT, plan_mode: true, model: "gpt-6.2-sol", backend_id: "codex" });
    expect(screen.getByRole("button", { name: "Plan on" })).toBeInTheDocument();
  });

  it("a tap made during the re-read is what is sent, and what the chip shows", async () => {
    const { host, renderUi } = await setup({ configure: (h) => reports(h, () => ({ plan_mode: false, model: null })) });
    renderUi(chat());
    expect(await screen.findByRole("button", { name: "Plan off" })).toBeInTheDocument();
    const held = host.hold("get_chat_snapshot");
    await userEvent.type(screen.getByRole("textbox", { name: "Message" }), "Go ahead{Enter}");
    await waitFor(() => expect(held).toHaveLength(1));
    await userEvent.click(screen.getByRole("button", { name: "Plan off" }));
    expect(screen.getByRole("button", { name: "Plan on" })).toBeInTheDocument();
    await waitFor(() => expect(host.rpcCalls("send_chat_message")).toHaveLength(1), { timeout: 4000 });
    expect(host.rpcCalls("send_chat_message")[0].params).toEqual({ ...NEXT, plan_mode: true });
    expect(screen.getByRole("button", { name: "Plan on" })).toBeInTheDocument();
  });
});

describe("a tap is sent once, then the host's report leads again", () => {
  it("tap Plan on, send, the desktop turns plan off, send again: the second send follows the report", async () => {
    let ts: unknown = { plan_mode: false, model: null };
    const { host, renderUi } = await setup({ configure: (h) => reports(h, () => ts) });
    renderUi(chat());
    await userEvent.click(await screen.findByRole("button", { name: "Plan off" }));
    expect(await send(host)).toEqual({ ...NEXT, plan_mode: true });
    ts = { plan_mode: false, model: "haiku", backend_id: "anthropic" };
    expect(await send(host, 2)).toEqual({ ...NEXT, model: "haiku", backend_id: "anthropic" });
    expect(screen.getByRole("button", { name: "Plan off" })).toBeInTheDocument();
  });

  it("a model picked while a send is in flight survives it; the sent Plan tap does not outlive the report", async () => {
    const { host, renderUi } = await setup({ configure: (h) => reports(h, () => PLAN_ON_HAIKU) });
    renderUi(chat());
    await userEvent.click(await screen.findByRole("button", { name: "Plan on" }));
    const held = host.hold("send_chat_message");
    await userEvent.type(screen.getByRole("textbox", { name: "Message" }), "Go ahead{Enter}");
    await waitFor(() => expect(held).toHaveLength(1), { timeout: 4000 });
    expect(held[0].params).toEqual({ ...NEXT, model: "haiku", backend_id: "anthropic" });
    await userEvent.click(screen.getByRole("button", { name: "Haiku 4.5 · Claude Code" }));
    await userEvent.click(await within(screen.getByRole("dialog")).findByText("GPT-6.2 Sol · Codex"));
    host.release("send_chat_message");
    held[0].resolve(null);
    // The desktop still reports plan on, so the next send carries it, with the model tapped since.
    expect(await send(host, 2)).toEqual({ ...NEXT, plan_mode: true, model: "gpt-6.2-sol", backend_id: "codex" });
  });
});

describe("sending", () => {
  it("a second message does not overtake a first whose re-read is pending", async () => {
    const { host, renderUi } = await setup({ configure: (h) => reports(h, () => ({ plan_mode: false, model: null })) });
    renderUi(chat());
    expect(await screen.findByRole("button", { name: "Plan off" })).toBeInTheDocument();
    const held = host.hold("get_chat_snapshot");
    const box = screen.getByRole("textbox", { name: "Message" });
    await userEvent.type(box, "First{Enter}");
    await waitFor(() => expect(held).toHaveLength(1));
    await userEvent.type(box, "Second{Enter}");
    host.release("get_chat_snapshot");
    held[0].resolve({ ...chatSnapshot(), turn_settings: { plan_mode: false, model: null } });
    await waitFor(() => expect(host.rpcCalls("send_chat_message")).toHaveLength(2), { timeout: 4000 });
    expect(host.rpcCalls("send_chat_message").map((c) => c.params.content)).toEqual(["First", "Second"]);
  });

  it("a failed send gives the words back only when nothing new was typed", async () => {
    const { host, renderUi } = await setup({
      configure: (h) => {
        reports(h, () => ({ plan_mode: false, model: null }));
        h.reply("send_chat_message", () => {
          throw "Agent session is not active";
        });
      },
    });
    renderUi(chat());
    const box = await screen.findByRole("textbox", { name: "Message" });
    const held = host.hold("get_chat_snapshot");
    await userEvent.type(box, "Go ahead{Enter}");
    await waitFor(() => expect(held).toHaveLength(1));
    await userEvent.type(box, "Typed meanwhile");
    host.release("get_chat_snapshot");
    held[0].resolve({ ...chatSnapshot(), turn_settings: { plan_mode: false, model: null } });
    await waitFor(() => expect(host.rpcCalls("send_chat_message")).toHaveLength(1));
    await waitFor(() => expect(screen.getByText("Agent session is not active")).toBeInTheDocument());
    expect(box).toHaveValue("Typed meanwhile");
  });
});

describe("an older host reports nothing", () => {
  it("behaves as before: the remembered settings are shown and sent", async () => {
    rememberSession(MACHINE.id, CHAT, { plan: true, model: { backend_id: "anthropic", model: "haiku", label: "Haiku 4.5 · Claude Code" } });
    const { host, renderUi } = await setup({ configure: (h) => reports(h, () => undefined) });
    renderUi(chat());
    expect(await screen.findByRole("button", { name: "Plan on" })).toBeInTheDocument();
    expect(await send(host)).toEqual({ ...NEXT, plan_mode: true, model: "haiku", backend_id: "anthropic" });
  });

  it("and with nothing remembered: Plan off, Default model, neither sent", async () => {
    const { host, renderUi } = await setup({ configure: (h) => reports(h, () => undefined) });
    renderUi(chat());
    expect(await screen.findByRole("button", { name: "Plan off" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Default model" })).toBeInTheDocument();
    expect(await send(host)).toEqual(NEXT);
  });
});
