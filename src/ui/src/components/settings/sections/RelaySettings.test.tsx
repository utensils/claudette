// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../../ui/test-render";
import { useAppStore } from "../../../stores/useAppStore";
import { makeDevice, makeStatus } from "../../relay/relayTestFixtures";
import type { RelayStatus } from "../../../types/relay";

const services = vi.hoisted(() => ({
  getRelayStatus: vi.fn(),
  startRelay: vi.fn(() => Promise.resolve()),
  relayRefreshTeams: vi.fn(() => Promise.resolve()),
  setRelayEnabled: vi.fn(() => Promise.resolve()),
  relayConfirmTeams: vi.fn((): Promise<void> => Promise.resolve()),
  relayLeaveTeam: vi.fn(() => Promise.resolve()),
  setRelayUrl: vi.fn(() => Promise.resolve()),
  setRelayDirectConnections: vi.fn(() => Promise.resolve()),
  clearRelayError: vi.fn(() => Promise.resolve()),
  relaySignInWithInvite: vi.fn(() => Promise.resolve()),
  relayStartOidc: vi.fn(() => Promise.resolve({ browser_url: "https://r/login", user_code: "482-913", expires_in: 600 })),
  relayRedeem: vi.fn(() => Promise.resolve()),
  relayConfirmAccount: vi.fn(() => Promise.resolve()),
  relayCancelFlow: vi.fn(() => Promise.resolve()),
  relayCreateTicket: vi.fn(() => Promise.resolve()),
  relayRevokeTicket: vi.fn(() => Promise.resolve()),
  relayApproveRequest: vi.fn(() => Promise.resolve()),
  relayDenyRequest: vi.fn(() => Promise.resolve()),
  relayRevokeDevice: vi.fn(() => Promise.resolve()),
  relaySignOut: vi.fn((): Promise<void> => Promise.resolve()),
  relayRemoveHere: vi.fn(() => Promise.resolve()),
  openUrl: vi.fn(() => Promise.resolve()),
  getAppSetting: vi.fn((): Promise<string | null> => Promise.resolve(null)),
  setAppSetting: vi.fn(() => Promise.resolve()),
  getRelayPathStats: vi.fn(() => Promise.reject(new Error("not in this test"))),
}));
vi.mock("../../../services/tauri", () => services);
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => undefined)) }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: vi.fn() }));
vi.mock("qrcode", () => ({ default: { toCanvas: vi.fn(() => Promise.resolve()) } }));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key, i18n: { language: "en" } }),
}));

import { RelaySettings } from "./RelaySettings";

const features = {
  pipe: true,
  direct_wss: false,
  iroh: false,
  push: false,
  teams: false,
  oidc: true,
  invite_codes: true,
  pages: false,
  mailbox: false,
};
const limits = { page_max_expiry_seconds: 2592000, mailbox_max_expiry_seconds: 2592000 };
const relay = {
  version: 1,
  relay_versions: [1],
  server_version: "0.1.0",
  features,
  limits,
  oidc_display_name: "Okta",
  pages_content_origin: null,
};

async function render(status: RelayStatus) {
  services.getRelayStatus.mockResolvedValue(status);
  useAppStore.setState({ relayStatus: status });
  const view = await renderUi(<RelaySettings />);
  return view.container;
}

function button(container: HTMLElement, text: string): HTMLButtonElement {
  const found = [...container.querySelectorAll("button")].find((b) => b.textContent === text);
  if (!found) throw new Error(`no button ${text}`);
  return found as HTMLButtonElement;
}

beforeEach(() => {
  vi.clearAllMocks();
  useAppStore.setState({ relayStatus: null });
});
afterEach(async () => {
  await cleanupUi();
});

describe("RelaySettings", () => {
  it("with the relay off shows only the connection settings and starts nothing", async () => {
    const c = await render(makeStatus({ enabled: false, phase: "off", url: "", devices: [] }));
    expect(c.querySelector("[data-phase='off']")).not.toBeNull();
    expect(c.textContent).toContain("relay_enabled");
    expect(c.textContent).not.toContain("relay_status_group");
    expect(c.textContent).not.toContain("relay_sign_in_group");
    expect(services.startRelay).not.toHaveBeenCalled();
  });

  it("turning it on goes through the relay command", async () => {
    const c = await render(makeStatus({ enabled: false, phase: "off" }));
    const toggle = c.querySelector<HTMLButtonElement>("[role='switch'][aria-label='relay_enabled']");
    await actUi(() => toggle?.click());
    expect(services.setRelayEnabled).toHaveBeenCalledWith(true);
  });

  it("naming authors for the agent is off by default and saves the relay_ setting", async () => {
    const c = await render(makeStatus({ enabled: false, phase: "off" }));
    expect(services.getAppSetting).toHaveBeenCalledWith("relay_name_authors_for_agent");
    const toggle = c.querySelector<HTMLButtonElement>("[role='switch'][aria-label='relay_name_authors']");
    expect(toggle?.getAttribute("aria-checked")).toBe("false");
    await actUi(() => toggle?.click());
    expect(services.setAppSetting).toHaveBeenCalledWith("relay_name_authors_for_agent", "true");
  });

  it("starts the client once when opened with the relay on", async () => {
    await render(makeStatus({ phase: "not_started" }));
    expect(services.startRelay).toHaveBeenCalledTimes(1);
  });

  it("names a team to confirm only while enrolled, and says when confirming it failed", async () => {
    const waiting = { team_id: "t1", name: "Platform", owner_name: "Sean", owned: false, only_member: false };
    const teams = { ...makeStatus().teams, available: true, unconfirmed: [waiting] };
    const off = await render(makeStatus({ enabled: false, phase: "off", teams }));
    expect(off.textContent).not.toContain("Platform");
    await cleanupUi();

    services.relayConfirmTeams.mockRejectedValueOnce({ code: "team_not_waiting", message: "gone" });
    const c = await render(makeStatus({ teams }));
    expect(c.textContent).toContain("Platform");
    await actUi(() => button(c, "relay_unconfirmed_confirm").click());
    expect(c.querySelector("[role='alert']")?.textContent).toContain("relay_error_team_not_waiting");
  });

  it("re-reads the teams once per visit", async () => {
    await render(makeStatus({ phase: "enrolled" }));
    expect(services.relayRefreshTeams).toHaveBeenCalledTimes(1);
    for (const phase of ["starting", "enrolled"] as const) {
      await actUi(() => useAppStore.setState({ relayStatus: makeStatus({ phase }) }));
    }
    expect(services.relayRefreshTeams).toHaveBeenCalledTimes(1);
    await cleanupUi();
    await render(makeStatus({ phase: "enrolled" }));
    expect(services.relayRefreshTeams).toHaveBeenCalledTimes(2);
  });

  it("does not ask for the teams with the relay off or its client not running", async () => {
    await render(makeStatus({ enabled: false, phase: "off" }));
    await cleanupUi();
    await render(makeStatus({ phase: "not_started" }));
    expect(services.relayRefreshTeams).not.toHaveBeenCalled();
  });

  it("offers invite and single sign-on when the relay has them", async () => {
    const c = await render(makeStatus({ phase: "signed_out", relay, connection: "offline", ready: false }));
    expect(c.textContent).toContain("relay_sign_in_group");
    expect(c.textContent).toContain("relay_invite_code");
    expect(c.textContent).toContain("relay_sign_in_oidc");
    expect(c.textContent).toContain("11111 22222 33333 44444 55555 66666");
    await actUi(() => button(c, "relay_sign_in_oidc").click());
    expect(services.relayStartOidc).toHaveBeenCalled();
    expect(services.openUrl).toHaveBeenCalledWith("https://r/login");
  });

  it("hides sign-in methods the relay does not offer", async () => {
    const c = await render(
      makeStatus({
        phase: "signed_out",
        relay: { ...relay, features: { ...features, oidc: false, invite_codes: false } },
      }),
    );
    expect(c.textContent).not.toContain("relay_invite_code");
    expect(c.textContent).not.toContain("relay_sign_in_oidc");
    expect(c.textContent).toContain("relay_join");
  });

  it("names the document and wake-up features when the relay has them", async () => {
    const on = { ...features, mailbox: true, pages: true, push: true };
    const c = await render(makeStatus({ relay: { ...relay, features: on } }));
    expect(c.textContent).toContain("relay_feature_mailbox");
    expect(c.textContent).toContain("relay_feature_pages");
    expect(c.textContent).toContain("relay_feature_push");
  });

  it("shows the browser code while signing in", async () => {
    const c = await render(
      makeStatus({ phase: "signing_in", relay, sign_in: { browser_url: "https://r/x", user_code: "482-913", expires_in: 600 } }),
    );
    expect(c.querySelector("[data-testid='relay-user-code']")?.textContent).toBe("482-913");
    await actUi(() => button(c, "relay_cancel").click());
    expect(services.relayCancelFlow).toHaveBeenCalled();
  });

  it("shows this device's fingerprint while waiting for approval", async () => {
    const c = await render(makeStatus({ phase: "awaiting_approval", relay, enrolment: { enrolment_id: "e", account_fingerprint: null, expires_in: 600 } }));
    expect(c.textContent).toContain("relay_awaiting_title");
    expect(c.textContent).toContain("11111 22222 33333 44444 55555 66666");
  });

  it("asks to compare the account fingerprint and sends the answer", async () => {
    const status = makeStatus({
      phase: "confirm_account",
      relay,
      enrolment: { enrolment_id: "e", account_fingerprint: "98765 43210 98765 43210 98765 43210", expires_in: 600 },
    });
    const c = await render(status);
    expect(c.textContent).toContain("98765 43210 98765 43210 98765 43210");
    await actUi(() => button(c, "relay_confirm_mismatch").click());
    expect(services.relayConfirmAccount).toHaveBeenLastCalledWith(false);
    await actUi(() => button(c, "relay_confirm_match").click());
    expect(services.relayConfirmAccount).toHaveBeenLastCalledWith(true);
  });

  it("when enrolled lists devices, approves requests and revokes after confirming", async () => {
    const c = await render(
      makeStatus({
        relay,
        account: { account_id: "acc", display_name: "Sean", fingerprint: "55555 44444 33333 22222 11111 00000" },
        devices: [
          makeDevice({ device_id: "self", name: "This Mac", is_self: true }),
          makeDevice({ device_id: "laptop", name: "Laptop" }),
        ],
        requests: [
          {
            enrolment_id: "enr-1",
            device_id: "new",
            kind: "mobile",
            name: "Pixel",
            device_fingerprint: "13579 24680 13579 24680 13579 24680",
            account_fingerprint: "55555 44444 33333 22222 11111 00000",
          },
        ],
      }),
    );
    expect(c.textContent).toContain("Laptop");
    expect(c.textContent).toContain("relay_device_this");
    expect(c.querySelector("[data-testid='relay-request']")?.textContent).toContain(
      "13579 24680 13579 24680 13579 24680",
    );
    await actUi(() => button(c, "relay_request_approve").click());
    expect(services.relayApproveRequest).toHaveBeenCalledWith("enr-1", "new");

    // One remove button: this device has none.
    await actUi(() => button(c, "relay_device_revoke").click());
    expect(services.relayRevokeDevice).not.toHaveBeenCalled();
    const confirm = [...c.querySelectorAll("button")].filter((b) => b.textContent === "relay_device_revoke");
    await actUi(() => confirm[confirm.length - 1].click());
    expect(services.relayRevokeDevice).toHaveBeenCalledWith("laptop", "retired");
  });

  const enrolled = () =>
    makeStatus({
      relay,
      connection: "offline",
      account: { account_id: "acc", display_name: "Sean", fingerprint: "55555 44444 33333 22222 11111 00000" },
      devices: [makeDevice({ device_id: "self", name: "This Mac", is_self: true })],
    });

  /** Sign out is only available with another device in the account. */
  const enrolledWithOther = () => ({
    ...enrolled(),
    devices: [
      makeDevice({ device_id: "self", name: "This Mac", is_self: true }),
      makeDevice({ device_id: "other", name: "Laptop", is_self: false }),
    ],
  });

  it("explains why the only device can't sign out, before any click", async () => {
    const c = await render(enrolled());
    expect(c.textContent).toContain("relay_sign_out_only_device");
    expect(c.textContent).not.toContain("relay_sign_out_desc");
    // Unavailable but still focusable, so the reason is announced.
    const signOut = button(c, "relay_sign_out");
    expect(signOut.getAttribute("aria-disabled")).toBe("true");
    expect(signOut.disabled).toBe(false);
    const reasonId = signOut.getAttribute("aria-describedby") ?? "";
    expect(document.getElementById(reasonId)?.textContent).toBe("relay_sign_out_only_device");
    signOut.focus();
    expect(document.activeElement).toBe(signOut);
    await actUi(() => button(c, "relay_sign_out").click());
    expect(c.textContent).not.toContain("relay_sign_out_confirm");
    expect(services.relaySignOut).not.toHaveBeenCalled();
    const row = c.querySelector<HTMLElement>("[data-testid='relay-remove-here']")!;
    expect(button(row, "relay_remove_here").disabled).toBe(false);
  });

  it("offers Sign out with another device in the account", async () => {
    const c = await render(enrolledWithOther());
    expect(c.textContent).toContain("relay_sign_out_desc");
    expect(c.textContent).not.toContain("relay_sign_out_only_device");
    expect(button(c, "relay_sign_out").hasAttribute("aria-disabled")).toBe(false);
    expect(button(c, "relay_sign_out").hasAttribute("aria-describedby")).toBe(false);
    await confirmIn(c, "relay_sign_out");
    expect(services.relaySignOut).toHaveBeenCalledTimes(1);
  });

  it("claims nothing while the device list is empty", async () => {
    const c = await render({ ...enrolled(), devices: [] });
    expect(c.textContent).not.toContain("relay_sign_out_only_device");
    expect(button(c, "relay_sign_out").disabled).toBe(false);
  });

  /** Click `label` inside `root`, then its confirm (the last button with that label). */
  async function confirmIn(root: HTMLElement, label: string) {
    await actUi(() => button(root, label).click());
    const all = [...root.querySelectorAll("button")].filter((b) => b.textContent === label);
    await actUi(() => all[all.length - 1].click());
  }

  it("removes the relay from this device locally after confirming, even offline", async () => {
    const c = await render(enrolled());
    const row = c.querySelector<HTMLElement>("[data-testid='relay-remove-here']")!;
    await actUi(() => button(row, "relay_remove_here").click());
    expect(services.relayRemoveHere).not.toHaveBeenCalled();
    expect(row.textContent).toContain("relay_remove_here_confirm");
    await confirmIn(row, "relay_remove_here");
    expect(services.relayRemoveHere).toHaveBeenCalledTimes(1);
  });

  it("offers the removal with the relay off while this device holds account data", async () => {
    const c = await render(
      makeStatus({ enabled: false, phase: "off", account: null, devices: [], local_account: true }),
    );
    expect(c.textContent).toContain("relay_this_device_group");
    const row = c.querySelector<HTMLElement>("[data-testid='relay-remove-here']")!;
    await confirmIn(row, "relay_remove_here");
    expect(services.relayRemoveHere).toHaveBeenCalledTimes(1);
  });

  it("offers the removal to a signed-out device whose key the relay already knows", async () => {
    const c = await render(
      makeStatus({
        phase: "signed_out",
        account: null,
        devices: [],
        local_account: true,
        error: { code: "device_known", message: "This device key is already known" },
      }),
    );
    expect(c.textContent).toContain("relay_error_device_known");
    const row = c.querySelector<HTMLElement>("[data-testid='relay-remove-here']")!;
    await actUi(() => button(row, "relay_remove_here").click());
    expect(services.relayRemoveHere).not.toHaveBeenCalled();
    await confirmIn(row, "relay_remove_here");
    expect(services.relayRemoveHere).toHaveBeenCalledTimes(1);
  });

  it("offers no removal when this device holds no account data", async () => {
    const c = await render(makeStatus({ enabled: false, phase: "off", account: null, devices: [], local_account: false }));
    expect(c.querySelector("[data-testid='relay-remove-here']")).toBeNull();
  });

  it("shows one removal row when enrolled", async () => {
    const c = await render(enrolled());
    expect(c.querySelectorAll("[data-testid='relay-remove-here']")).toHaveLength(1);
    expect(c.textContent).not.toContain("relay_this_device_group");
  });

  it("offers the local removal, with its confirm, when the relay refuses Sign out", async () => {
    services.relaySignOut.mockRejectedValueOnce({ code: "not_connected", message: "not connected" });
    const c = await render(enrolledWithOther());
    await confirmIn(c, "relay_sign_out");
    expect(services.relaySignOut).toHaveBeenCalledTimes(1);
    const row = c.querySelector<HTMLElement>("[data-testid='relay-remove-here']")!;
    expect(c.textContent).toContain("relay_remove_here_offer");
    expect(row.textContent).toContain("relay_remove_here_confirm");
    expect(services.relayRemoveHere).not.toHaveBeenCalled();
    const all = [...row.querySelectorAll("button")].filter((b) => b.textContent === "relay_remove_here");
    await actUi(() => all[all.length - 1].click());
    expect(services.relayRemoveHere).toHaveBeenCalledTimes(1);
  });

  it.each([
    ["sign_out_unfinished", "relay_remove_here_unfinished"],
    ["refused", "relay_remove_here_refused"],
  ] as const)("opens the removal's confirm when the state offers it (%s)", async (reason, text) => {
    // Signed out, or the client stopped by a failed sign-out: no Account group.
    for (const status of [
      { ...enrolledWithOther(), removal_offer: reason },
      makeStatus({ phase: "signed_out", account: null, devices: [], removal_offer: reason }),
      makeStatus({ phase: "not_started", account: null, devices: [], removal_offer: reason }),
    ]) {
      services.relayRemoveHere.mockClear();
      const c = await render(status);
      const row = c.querySelector<HTMLElement>("[data-testid='relay-remove-here']")!;
      expect(c.textContent).toContain(text);
      expect(row.textContent).toContain("relay_remove_here_confirm");
      expect(services.relayRemoveHere).not.toHaveBeenCalled();
      await actUi(() => button(row, "relay_remove_here").click());
      expect(services.relayRemoveHere).toHaveBeenCalledTimes(1);
      await cleanupUi();
    }
  });

  it("opens the confirm when the offer arrives while the pane is open", async () => {
    const c = await render(enrolledWithOther());
    const row = () => c.querySelector<HTMLElement>("[data-testid='relay-remove-here']")!;
    expect(row().textContent).not.toContain("relay_remove_here_confirm");
    await actUi(() =>
      useAppStore.setState({ relayStatus: { ...enrolledWithOther(), removal_offer: "refused" } }),
    );
    expect(row().textContent).toContain("relay_remove_here_confirm");
  });

  it("offers the removal once a Sign out stopped at the keychain", async () => {
    const c = await render(enrolledWithOther());
    services.relaySignOut.mockImplementationOnce(() => {
      // What Rust publishes: the client is stopped, the wipe did not finish.
      useAppStore.setState({
        relayStatus: makeStatus({
          phase: "not_started",
          account: null,
          devices: [],
          removal_offer: "sign_out_unfinished",
        }),
      });
      return Promise.reject({ code: "keychain", message: "refused" });
    });
    await confirmIn(c, "relay_sign_out");
    expect(c.textContent).toContain("relay_error_keychain");
    expect(c.textContent).toContain("relay_remove_here_unfinished");
    const row = c.querySelector<HTMLElement>("[data-testid='relay-remove-here']")!;
    expect(row.textContent).toContain("relay_remove_here_confirm");
  });

  it("says that keychain items may remain after a removal", async () => {
    const c = await render(
      makeStatus({
        enabled: false,
        url: "",
        phase: "off",
        account: null,
        devices: [],
        local_account: false,
        error: { code: "keychain_item_left", message: "x" },
      }),
    );
    expect(c.querySelector("[role='alert']")?.textContent).toContain("relay_error_keychain_item_left");
  });

  it("does not offer the local removal when Sign out fails for another reason", async () => {
    services.relaySignOut.mockRejectedValueOnce({ code: "timeout", message: "timed out" });
    const c = await render(enrolledWithOther());
    await confirmIn(c, "relay_sign_out");
    const row = c.querySelector<HTMLElement>("[data-testid='relay-remove-here']")!;
    expect(c.textContent).not.toContain("relay_remove_here_offer");
    expect(row.textContent).not.toContain("relay_remove_here_confirm");
  });

  it("shows a live ticket's code and QR, with no way to copy its secret link", async () => {
    const c = await render(
      makeStatus({
        ticket: {
          ticket_id: "t-1",
          code: "K7QM-2XPA-9DRT",
          qr_url: "https://relay.example.com/enrol#v=1&s=SECRET&d=x",
          expires_in: 600,
          expires_at_ms: Date.now() + 600_000,
        },
      }),
    );
    const ticket = c.querySelector("[data-testid='relay-ticket']");
    expect(ticket?.textContent).toContain("K7QM-2XPA-9DRT");
    expect(ticket?.querySelector("canvas")).not.toBeNull();
    expect(c.textContent).not.toContain("relay_ticket_copy_link");
    expect(c.textContent).not.toContain("SECRET");
  });

  it("hides an expired ticket's code and QR", async () => {
    const c = await render(
      makeStatus({
        ticket: {
          ticket_id: "t-1",
          code: "K7QM-2XPA-9DRT",
          qr_url: "https://relay.example.com/enrol#v=1&s=SECRET&d=x",
          expires_in: 600,
          expires_at_ms: Date.now() - 1,
        },
      }),
    );
    expect(c.querySelector("[data-testid='relay-ticket']")).toBeNull();
    expect(c.querySelector("canvas")).toBeNull();
    expect(c.textContent).not.toContain("K7QM-2XPA-9DRT");
    expect(c.querySelector("[data-testid='relay-ticket-expired']")?.textContent).toBe("relay_ticket_expired");
  });

  it("says what to do when the account's own identity changed", async () => {
    const c = await render(
      makeStatus({
        ready: false,
        log_problem: {
          code: "identity_changed",
          message: "changed",
          identity: { pinned: "11111 22222", presented: "33333 44444" },
        },
      }),
    );
    expect(c.textContent).toContain("relay_log_problem_title");
    expect(c.textContent).toContain("relay_log_problem_identity_changed");
    expect(c.textContent).not.toContain("relay_error_identity_changed");
    expect(c.querySelector("[data-testid='relay-identities']")?.textContent).toBe(
      "relay_identity_pinned11111 22222relay_identity_presented33333 44444",
    );
  });

  it("shows rollback and unavailable logs as localized problems", async () => {
    const c = await render(
      makeStatus({
        ready: false,
        log_problem: { code: "device_log_rollback", message: "rollback" },
        error: { code: "device_log_unavailable", message: "offline" },
      }),
    );
    expect(c.textContent).toContain("relay_log_problem_title");
    expect(c.textContent).toContain("relay_error_device_log_rollback");
    expect(c.textContent).toContain("relay_error_device_log_unavailable");
    expect(c.textContent).toContain("relay_connection_verifying");
    await actUi(() => button(c, "relay_dismiss").click());
    expect(services.clearRelayError).toHaveBeenCalled();
  });

  it("saves the URL through the relay command and shows its error", async () => {
    services.setRelayUrl.mockRejectedValueOnce({ code: "invalid_url", message: "bad" });
    const c = await render(makeStatus({ enabled: false, phase: "off", url: "" }));
    const input = c.querySelector<HTMLInputElement>("input[type='url']");
    if (!input) throw new Error("no url input");
    await actUi(() => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      setter?.call(input, "http://relay.example.com");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await actUi(() => button(c, "relay_url_save").click());
    expect(services.setRelayUrl).toHaveBeenCalledWith("http://relay.example.com");
    expect(c.textContent).toContain("relay_error_invalid_url");
  });
});
