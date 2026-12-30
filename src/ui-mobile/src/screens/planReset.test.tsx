import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { forgetSessions, rememberSession } from "../chat/sessionSettings";
import { chatSnapshot, planSnapshot } from "../dev/fixtures";
import { MACHINE, setup } from "../test/harness";
import { ChatScreen } from "./ChatScreen";
import { InboxScreen } from "./InboxScreen";
import { PlanScreen } from "./PlanScreen";

// A session this phone put in plan mode keeps sending `plan_mode: true`. An approved plan leaves plan
// mode, so after approving it, wherever that happens, the next message must not carry it again.

const CHAT = "chat-2";

const chat = () => (
  <ChatScreen machine={MACHINE} chatSessionId={CHAT} workspaceId="ws-1" title="Order history pagination" onBack={vi.fn()} onReviewPlan={vi.fn()} onPairAgain={vi.fn()} />
);

async function sendNext(host: Awaited<ReturnType<typeof setup>>["host"]) {
  await userEvent.type(await screen.findByRole("textbox", { name: "Message" }), "Go ahead{Enter}");
  await waitFor(() => expect(host.rpcCalls("send_chat_message")).toHaveLength(1));
  return host.rpcCalls("send_chat_message")[0].params;
}

const NEXT = { chat_session_id: CHAT, content: "Go ahead", message_id: expect.any(String), permission_level: "full" };

describe("after a plan is approved the next message does not re-enter plan mode", () => {
  beforeEach(() => {
    forgetSessions();
    rememberSession(MACHINE.id, CHAT, { plan: true });
  });

  it("from the Inbox", async () => {
    const { host, renderUi } = await setup();
    const { rerenderUi } = renderUi(<InboxScreen machine={MACHINE} onPairAgain={vi.fn()} onOpenChat={vi.fn()} onReviewPlan={vi.fn()} />);
    const card = (await screen.findByRole("heading", { name: "Order history pagination" })).closest("article") as HTMLElement;
    await userEvent.click(within(card).getByRole("button", { name: "Approve" }));
    await waitFor(() => expect(host.rpcCalls("submit_plan_approval")).toHaveLength(1));
    rerenderUi(chat());
    expect(await sendNext(host)).toEqual(NEXT);
  });

  it("from the plan screen", async () => {
    const { host, renderUi } = await setup();
    const { rerenderUi } = renderUi(
      <PlanScreen machine={MACHINE} chatSessionId={CHAT} toolUseId="tool-p" title="Order history pagination" onBack={vi.fn()} onPairAgain={vi.fn()} />,
    );
    await userEvent.click(await screen.findByRole("button", { name: "Approve and run" }));
    await waitFor(() => expect(host.rpcCalls("submit_plan_approval")).toHaveLength(1));
    rerenderUi(chat());
    expect(await sendNext(host)).toEqual(NEXT);
  });

  it("from the chat", async () => {
    const { host, renderUi } = await setup({ configure: (h) => h.reply("get_chat_snapshot", () => planSnapshot()) });
    renderUi(chat());
    await userEvent.click(await screen.findByRole("button", { name: "Approve" }));
    await waitFor(() => expect(host.rpcCalls("submit_plan_approval")).toHaveLength(1));
    expect(await sendNext(host)).toEqual(NEXT);
  });

  it("stays on when the plan is denied", async () => {
    const { host, renderUi } = await setup();
    const { rerenderUi } = renderUi(
      <PlanScreen machine={MACHINE} chatSessionId={CHAT} toolUseId="tool-p" title="Order history pagination" onBack={vi.fn()} onPairAgain={vi.fn()} />,
    );
    await userEvent.click(await screen.findByRole("button", { name: "Keep planning" }));
    await waitFor(() => expect(host.rpcCalls("submit_plan_approval")).toHaveLength(1));
    rerenderUi(chat());
    expect(await sendNext(host)).toEqual({ ...NEXT, plan_mode: true });
  });
});

describe("a chat the phone knows nothing about", () => {
  it("reads what the host applies, Plan off and Default model, and sends neither", async () => {
    forgetSessions();
    const { host, renderUi } = await setup({ configure: (h) => h.reply("get_chat_snapshot", () => chatSnapshot()) });
    renderUi(chat());
    expect(await screen.findByRole("button", { name: "Plan off" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Default model" })).toBeInTheDocument();
    expect(await sendNext(host)).toEqual(NEXT);
  });

  it("shows and sends Default model when the remembered model is no longer in the host's list", async () => {
    forgetSessions();
    rememberSession(MACHINE.id, CHAT, { model: { backend_id: "anthropic", model: "retired-9", label: "Retired 9" } });
    const { host, renderUi } = await setup();
    renderUi(chat());
    await waitFor(() => expect(host.rpcCalls("list_models").length).toBeGreaterThan(0));
    expect(await screen.findByRole("button", { name: "Default model" })).toBeInTheDocument();
    expect(screen.queryByText("Retired 9")).not.toBeInTheDocument();
    expect(await sendNext(host)).toEqual(NEXT);
  });
});
