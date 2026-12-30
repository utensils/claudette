import { act, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { chatSnapshot } from "../dev/fixtures";
import { MACHINE, setup } from "../test/harness";
import { PlanScreen } from "./PlanScreen";

function ui(overrides: Partial<Parameters<typeof PlanScreen>[0]> = {}) {
  return (
    <PlanScreen
      machine={MACHINE}
      chatSessionId="chat-2"
      toolUseId="tool-p"
      title="Order history pagination"
      onBack={vi.fn()}
      onPairAgain={vi.fn()}
      {...overrides}
    />
  );
}

describe("PlanScreen", () => {
  it("shows numbered steps, the counts and the risk callout", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    expect(await screen.findByText("Add a cursor type")).toBeInTheDocument();
    expect(screen.getByText("6 steps · touches 2 files · 1 migration")).toBeInTheDocument();
    expect(screen.getByRole("list", { name: "Steps" }).querySelectorAll("li")).toHaveLength(6);
    expect(screen.getByText("Includes a database migration")).toBeInTheDocument();
  });

  it("Approve and run approves, refreshes the inbox and leaves", async () => {
    const onBack = vi.fn();
    const { host, renderUi } = await setup();
    renderUi(ui({ onBack }));
    await userEvent.click(await screen.findByRole("button", { name: "Approve and run" }));
    await waitFor(() => expect(onBack).toHaveBeenCalled());
    expect(host.rpcCalls("submit_plan_approval")[0].params).toMatchObject({
      chat_session_id: "chat-2",
      tool_use_id: "tool-p",
      approved: true,
    });
  });

  it("Keep planning sends the typed changes as the reason", async () => {
    const onBack = vi.fn();
    const { host, renderUi } = await setup();
    renderUi(ui({ onBack }));
    await screen.findByText("Add a cursor type");
    await userEvent.type(screen.getByRole("textbox", { name: "Ask for changes" }), "Split the migration out");
    await userEvent.click(screen.getByRole("button", { name: "Keep planning" }));
    await waitFor(() => expect(onBack).toHaveBeenCalled());
    expect(host.rpcCalls("submit_plan_approval")[0].params).toMatchObject({
      approved: false,
      reason: "Split the migration out",
    });
  });

  it("Keep planning without text sends no reason", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await userEvent.click(await screen.findByRole("button", { name: "Keep planning" }));
    await waitFor(() => expect(host.rpcCalls("submit_plan_approval")).toHaveLength(1));
    expect(host.rpcCalls("submit_plan_approval")[0].params.reason).toBeUndefined();
  });

  it("says so when the plan was already decided elsewhere", async () => {
    const { renderUi } = await setup({ configure: (h) => h.reply("get_chat_snapshot", () => chatSnapshot({ pending_controls: [] })) });
    renderUi(ui());
    expect(await screen.findByText("Already decided")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Approve and run" })).not.toBeInTheDocument();
  });

  it("treats a 'no longer pending' answer as decided, and keeps the buttons for any other failure", async () => {
    let message = "Something broke";
    const { renderUi } = await setup({
      configure: (h) =>
        h.reply("submit_plan_approval", () => {
          throw message;
        }),
    });
    renderUi(ui());
    await userEvent.click(await screen.findByRole("button", { name: "Approve and run" }));
    expect(await screen.findByText("Something broke")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Approve and run" })).not.toBeDisabled();
    message = "No pending permission request for tool_use_id tool-p (pending: [])";
    await userEvent.click(screen.getByRole("button", { name: "Approve and run" }));
    expect(await screen.findByText("Already decided")).toBeInTheDocument();
  });

  it("keeps the plan on screen, with the buttons off, while the link is down", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText("Add a cursor type");
    act(() => host.drop("saved-1"));
    expect(await screen.findByText("Reconnecting")).toBeInTheDocument();
    expect(screen.getByText("Add a cursor type")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Approve and run" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Keep planning" })).toBeDisabled();
  });
});

describe("PlanScreen roles", () => {
  it("shows the plan read-only to a collaborator: no Approve and run, no Ask for changes", async () => {
    const { renderUi } = await setup({ role: "collaborator" });
    renderUi(ui());
    expect(await screen.findByText("Add a cursor type")).toBeInTheDocument();
    expect(screen.getByText(/View only/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Approve and run" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Keep planning" })).not.toBeInTheDocument();
    expect(screen.queryByRole("textbox", { name: "Ask for changes" })).not.toBeInTheDocument();
  });

  it("lets an approver decide", async () => {
    const { renderUi } = await setup({ role: "approver" });
    renderUi(ui());
    expect(await screen.findByRole("button", { name: "Approve and run" })).toBeEnabled();
    expect(screen.queryByText(/View only/)).not.toBeInTheDocument();
  });

  it("has an ask field whose caption wraps rather than a placeholder that can be cut off", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    const field = await screen.findByRole("textbox", { name: "Ask for changes" });
    expect(field).not.toHaveAttribute("placeholder");
  });
});
