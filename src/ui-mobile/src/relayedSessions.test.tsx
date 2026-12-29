import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { App } from "./App";
import { MobileClient } from "./client";
import type { MockHost } from "./client/mockHost";
import { setup } from "./test/harness";

// A relayed machine through its life, from the Pair screen on. The mock host
// reports states as `src-mobile/src/relay_link.rs` does.

const ID = "relay:d1";

const enrolled = (h: MockHost) => {
  h.relay = { supported: true, unsupported_reason: null, relay_url: "https://relay.example", enrolled: true, turned_off: false, removed: null, store_name: "the iOS Keychain" };
  h.relayDevices = [
    { device_id: "d1", name: "Studio Mac", kind: "desktop", fingerprint: "ab:cd", is_self: false, online: { connectable: true, app_version: "0.31.0" } },
  ];
};

/** The Relay screen's machine list. */
async function machines() {
  const s = await setup({ connect: false, configure: enrolled });
  s.renderUi(<App />);
  await userEvent.click(await screen.findByRole("button", { name: "Your machines over the relay" }));
  await screen.findByText("Studio Mac");
  return s;
}

/** Studio Mac, opened from the list. */
async function opened() {
  const s = await machines();
  await userEvent.click(screen.getByText("Studio Mac"));
  await screen.findByRole("tablist", { name: "Main tabs" });
  return s;
}

const pill = (state: string) => screen.findByRole("button", { name: `Studio Mac, ${state}. Switch machine` });
const commands = (host: MockHost, name: string) => host.calls.filter((c) => c.command === name);

describe("a relayed machine", () => {
  it("shows as connected once it is open, and loads", async () => {
    const { host } = await opened();
    expect(await pill("Connected")).toBeInTheDocument();
    expect(await screen.findByRole("tab", { name: "Inbox, 3 waiting" })).toBeInTheDocument();
    expect(host.rpcCalls("capabilities").filter((c) => c.connectionId === ID)).toHaveLength(1);
  });

  it("stays on the list with the error when opening fails, and is not connected", async () => {
    const { host, client } = await machines();
    host.relayConnectError = "That machine ended the session.";
    await userEvent.click(screen.getByText("Studio Mac"));
    expect(await screen.findByRole("alert")).toHaveTextContent("That machine ended the session.");
    expect(screen.queryByRole("tablist")).not.toBeInTheDocument();
    expect(client.connections.get(ID)).toBeUndefined();
  });

  it("is neither reopened nor connected after the app restarts", async () => {
    const { host, client, renderUi } = await setup({ connect: false, configure: enrolled });
    renderUi(<App />);
    await userEvent.click(await screen.findByRole("button", { name: "Your machines over the relay" }));
    await screen.findByText("Studio Mac");
    expect(commands(host, "relay_connect")).toHaveLength(0);
    expect(client.connections.get(ID)).toBeUndefined();
  });

  it("is what the native side says when only the web view restarted", async () => {
    const { host } = await opened();
    act(() => host.endSession(ID));
    const reloaded = new MobileClient({ transport: host, foreground: host.foreground });
    await reloaded.start();
    expect(reloaded.connections.get(ID)?.state).toBe("ended");
  });

  it("is checked when the app comes back, and says so if the session is gone", async () => {
    const { host } = await opened();
    await pill("Connected");
    act(() => host.comeToForeground());
    expect(commands(host, "resume_connections")).toHaveLength(1);
    expect(await pill("Connected")).toBeInTheDocument();

    host.onResume = () => host.endSession(ID);
    act(() => host.comeToForeground());
    expect(await pill("Disconnected")).toBeInTheDocument();
    expect(screen.getByText("The connection to Studio Mac was lost.")).toBeInTheDocument();
  });

  it("does not stay connected if the event of its end was missed in the background", async () => {
    const { host } = await opened();
    await pill("Connected");
    host.setStateQuietly(ID, { state: "ended", reason: "ended_by_host" });
    act(() => host.comeToForeground());
    expect(await pill("Disconnected")).toBeInTheDocument();
    expect(screen.getByText("Studio Mac ended the session.")).toBeInTheDocument();
  });

  it("shows a dropped session as disconnected, keeps what was loaded, and connects again on request only", async () => {
    const { host } = await opened();
    await screen.findByRole("tab", { name: "Inbox, 3 waiting" });
    act(() => host.endSession(ID));
    expect(await pill("Disconnected")).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "Inbox, 3 waiting" })).toBeInTheDocument();
    expect(commands(host, "relay_connect")).toHaveLength(1);

    // Still away: the banner says why, and stays.
    host.relayConnectError = "That machine is offline.";
    await userEvent.click(screen.getByRole("button", { name: "Connect again" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("That machine is offline.");
    expect(await pill("Disconnected")).toBeInTheDocument();

    host.relayConnectError = null;
    await userEvent.click(screen.getByRole("button", { name: "Connect again" }));
    expect(await pill("Connected")).toBeInTheDocument();
    expect(commands(host, "relay_connect").at(-1)?.args).toEqual({ deviceId: "d1" });
    expect(screen.queryByRole("button", { name: "Connect again" })).not.toBeInTheDocument();
    await waitFor(() => expect(host.rpcCalls("capabilities").filter((c) => c.connectionId === ID)).toHaveLength(2));
  });

  it.each([
    ["device_revoked", "this phone was removed from your account"],
    ["access_revoked", "access was revoked"],
    ["device_log_rollback", "the relay served an older device list"],
    ["device_log_unavailable", "your device list couldn't be fetched"],
    ["ended_by_host", "Studio Mac ended the session."],
    [null, "The session with Studio Mac ended."],
    // The native side passes on only codes it knows; the screen holds that line too.
    ["<b>call 555-0100</b>", "The session with Studio Mac ended."],
  ])("says why the session ended (%s) and changes nothing else", async (reason, text) => {
    const { host } = await opened();
    await pill("Connected");
    const before = host.calls.length;
    act(() => host.endSession(ID, reason));
    expect(await pill("Disconnected")).toBeInTheDocument();
    expect(within(screen.getByRole("status")).getByText(text, { exact: false })).toBeInTheDocument();
    expect(screen.queryByText(/555-0100/)).not.toBeInTheDocument();
    // The reason is the other side's word: nothing is sent, forgotten or turned off.
    expect(host.calls.slice(before)).toEqual([]);
  });

  it("is closed and forgotten when the user leaves it, and opens afresh", async () => {
    const { host, client } = await opened();
    await userEvent.click(await pill("Connected"));
    await screen.findByRole("heading", { name: "Pair with Claudette" });
    expect(commands(host, "disconnect").map((c) => c.args)).toEqual([{ id: ID }]);
    expect(client.connections.get(ID)).toBeUndefined();

    await userEvent.click(await screen.findByRole("button", { name: "Your machines over the relay" }));
    await userEvent.click(await screen.findByText("Studio Mac"));
    expect(await pill("Connected")).toBeInTheDocument();
    expect(await screen.findByRole("tab", { name: "Inbox, 3 waiting" })).toBeInTheDocument();
  });

  it("opens once however often it is asked, also from another tab", async () => {
    const { host } = await opened();
    act(() => host.endSession(ID));
    host.heldOpens = [];
    await userEvent.click(await screen.findByRole("button", { name: "Connect again" }));
    await userEvent.click(screen.getByRole("tab", { name: "Workspaces" }));
    expect(await screen.findByRole("button", { name: "Connect again" })).toBeDisabled();
    expect(host.heldOpens).toHaveLength(1);
    await act(async () => host.heldOpens?.[0]());
    expect(await pill("Connected")).toBeInTheDocument();
    expect(commands(host, "relay_connect")).toHaveLength(2);
  });

  it("leaves no session behind when the user leaves while it is connecting again", async () => {
    const { host, client } = await opened();
    act(() => host.endSession(ID));
    host.heldOpens = [];
    await userEvent.click(await screen.findByRole("button", { name: "Connect again" }));
    await userEvent.click(await pill("Disconnected"));
    await screen.findByRole("heading", { name: "Pair with Claudette" });
    await act(async () => host.heldOpens?.[0]());
    expect(await host.invoke("connection_states")).not.toContainEqual(expect.objectContaining({ connection_id: ID }));
    expect(client.connections.get(ID)).toBeUndefined();

    // The refused open does not stand in the way of a new one.
    host.heldOpens = null;
    await userEvent.click(await screen.findByRole("button", { name: "Your machines over the relay" }));
    await userEvent.click(await screen.findByText("Studio Mac"));
    expect(await pill("Connected")).toBeInTheDocument();
  });

  it("loads again when a new session replaces a live one", async () => {
    const { host, client } = await opened();
    await pill("Connected");
    const asked = () => host.rpcCalls("capabilities").filter((c) => c.connectionId === ID).length;
    expect(asked()).toBe(1);
    await act(async () => void (await client.connectRelayed("d1")));
    await waitFor(() => expect(asked()).toBe(2));
  });

  it("is not connected any more once the relay is turned off", async () => {
    const { host, client } = await machines();
    // Left open by an earlier life of the web view.
    act(() => host.setState(ID, { state: "connected" }));
    expect(client.connections.isConnected(ID)).toBe(true);
    await userEvent.click(screen.getByRole("button", { name: "Turn off the relay on this phone" }));
    await waitFor(() => expect(client.connections.get(ID)).toBeUndefined());
  });

  it("shows as connected when a push wake reopened it", async () => {
    const { host, renderUi } = await setup({ connect: false, configure: enrolled });
    renderUi(<App />);
    await screen.findByRole("heading", { name: "Pair with Claudette" });
    act(() => host.wake({ id: ID, name: "Studio Mac" }));
    expect(await pill("Connected")).toBeInTheDocument();
  });
});
