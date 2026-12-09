import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { App } from "./App";
import { setup } from "./test/harness";

vi.mock("./services/rpc", () => ({
  relayStatus: vi.fn(async () => ({
    supported: true,
    unsupported_reason: null,
    relay_url: null,
    enrolled: false,
    turned_off: false,
    removed: null,
    store_name: null,
  })),
  disconnect: vi.fn(async () => undefined),
}));

describe("App", () => {
  it("boots to Pair, opens a machine into the tabs, and shows the needs-you badge", async () => {
    const { renderUi } = await setup({ connect: false });
    renderUi(<App />);
    expect(await screen.findByRole("heading", { name: "Pair with Claudette" })).toBeInTheDocument();
    await userEvent.click(await screen.findByRole("button", { name: /Studio/ }));
    const tabs = await screen.findByRole("tablist", { name: "Main tabs" });
    expect(within(tabs).getAllByRole("tab")).toHaveLength(4);
    expect(await within(tabs).findByRole("tab", { name: "Inbox, 3 waiting" })).toHaveAttribute("aria-selected", "true");
  });

  it("opens a chat from the Inbox and comes back", async () => {
    const { renderUi } = await setup({ connect: false });
    renderUi(<App />);
    await userEvent.click(await screen.findByRole("button", { name: /Studio/ }));
    await userEvent.click(await screen.findByRole("button", { name: "Open chat: Saved payment methods" }));
    expect(await screen.findByRole("textbox", { name: "Message" })).toBeInTheDocument();
    expect(screen.queryByRole("tablist")).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(await screen.findByRole("tablist", { name: "Main tabs" })).toBeInTheDocument();
  });

  it("shows the plan from the Inbox's Review plan and returns after approving", async () => {
    const { renderUi } = await setup({ connect: false });
    renderUi(<App />);
    await userEvent.click(await screen.findByRole("button", { name: /Studio/ }));
    await userEvent.click(await screen.findByRole("button", { name: "Review plan" }));
    await userEvent.click(await screen.findByRole("button", { name: "Approve and run" }));
    expect(await screen.findByRole("tablist", { name: "Main tabs" })).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByRole("heading", { name: "Order history pagination" })).not.toBeInTheDocument());
  });

  it("gates a tab by what the host supports", async () => {
    const { renderUi } = await setup({ connect: false, profile: "legacy-desktop" });
    renderUi(<App />);
    await userEvent.click(await screen.findByRole("button", { name: /Studio/ }));
    await userEvent.click(await screen.findByRole("tab", { name: "Factories" }));
    expect(await screen.findByText("Update Claudette on your desktop")).toBeInTheDocument();
  });

  it("keeps the Relay screen reachable from Pair and back", async () => {
    const { renderUi } = await setup({ connect: false });
    renderUi(<App />);
    await userEvent.click(await screen.findByRole("button", { name: "Add this phone to your relay account" }));
    expect(await screen.findByRole("heading", { name: "Relay" })).toBeInTheDocument();
    expect(await screen.findByText("Add this phone to your account")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(await screen.findByRole("heading", { name: "Pair with Claudette" })).toBeInTheDocument();
  });

  it("switching machine returns to Pair", async () => {
    const { renderUi } = await setup({ connect: false });
    renderUi(<App />);
    await userEvent.click(await screen.findByRole("button", { name: /Studio/ }));
    await userEvent.click(await screen.findByRole("button", { name: "Studio" }));
    expect(await screen.findByRole("heading", { name: "Pair with Claudette" })).toBeInTheDocument();
  });
});
