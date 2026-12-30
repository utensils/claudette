import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { setup } from "../test/harness";
import { RelayScreen } from "./RelayScreen";

const ui = (onConnected = vi.fn(), onBack = vi.fn()) => <RelayScreen onConnected={onConnected} onBack={onBack} />;

describe("RelayScreen", () => {
  it("offers a scan and the by-hand fields, with the address and code kept lower case and uncorrected", async () => {
    const { renderUi } = await setup({ connect: false });
    renderUi(ui());
    expect(await screen.findByRole("heading", { name: "Add this phone to your account" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Scan QR code" })).toBeInTheDocument();
    for (const name of ["Relay address", "Code"]) {
      const field = screen.getByRole("textbox", { name });
      expect(field).toHaveAttribute("autocapitalize", "none");
      expect(field).toHaveAttribute("autocorrect", "off");
      expect(field).toHaveAttribute("spellcheck", "false");
    }
    expect(screen.getByRole("textbox", { name: "Relay address" })).toHaveAttribute("inputmode", "url");
  });

  it("lists the account's machines and connects to one", async () => {
    const onConnected = vi.fn();
    const { host, renderUi } = await setup({
      connect: false,
      configure: (h) => {
        h.relay = { supported: true, unsupported_reason: null, relay_url: "https://relay.example", enrolled: true, turned_off: false, removed: null, store_name: "the iOS Keychain" };
        h.relayDevices = [
          { device_id: "d1", name: "Studio", kind: "desktop", fingerprint: "ab:cd", is_self: false, online: { connectable: true, app_version: "0.31.0" } },
          { device_id: "d2", name: "This phone", kind: "mobile", fingerprint: "ef:01", is_self: true, online: null },
        ];
      },
    });
    renderUi(ui(onConnected));
    expect(await screen.findByText("Studio")).toBeInTheDocument();
    await userEvent.click(screen.getByText("Studio"));
    await vi.waitFor(() => expect(onConnected).toHaveBeenCalledWith({ id: "relay:d1", name: "Studio" }));
    expect(host.calls.some((c) => c.command === "relay_connect")).toBe(true);
  });

  it("says why the relay is unavailable on this phone", async () => {
    const { renderUi } = await setup({
      connect: false,
      configure: (h) => {
        h.relay = { supported: false, unsupported_reason: "Relay sign-in is not available on Android yet", relay_url: null, enrolled: false, turned_off: false, removed: null, store_name: null };
      },
    });
    renderUi(ui());
    expect(await screen.findByText("Relay sign-in is not available on Android yet")).toBeInTheDocument();
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
  });
});
