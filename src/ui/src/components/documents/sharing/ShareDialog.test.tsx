// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../../ui/test-render";
import { useAppStore } from "../../../stores/useAppStore";
import type { RelayContact, RelayStatus } from "../../../types/relay";
import { SEAN, TEAM, makeContact, makeTeam, makeTeamsStatus } from "../../people/peopleFixtures";
import { buttonByText, click, settle } from "../../people/testUtils";
import { makeDiscovery } from "./sharingFixtures";

const services = vi.hoisted(() => ({
  relayShareDocument: vi.fn(),
  relayListShares: vi.fn(),
  relayWithdrawShare: vi.fn(),
}));
vi.mock("../../../services/tauri/relayDocuments", () => services);
const people = vi.hoisted(() => ({ relayCompareFingerprint: vi.fn() }));
vi.mock("../../../services/tauri", () => people);
vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) => (opts ? `${key}:${JSON.stringify(opts)}` : key),
    i18n: { language: "en" },
  }),
}));

import { ShareDialog } from "./ShareDialog";

const DOC = "0b8f5c1e-3a2d-4c6b-9e7f-1a2b3c4d5e6f";

function statusWith(contact: RelayContact, overrides: Partial<RelayStatus> = {}): RelayStatus {
  return makeTeamsStatus(contact, { relay: makeDiscovery(), ...overrides });
}

function personRadio(): HTMLInputElement {
  const row = document.querySelector('[data-testid="share-person"]');
  const input = row?.querySelector<HTMLInputElement>('input[type="radio"]');
  if (!input) throw new Error("no person radio");
  return input;
}

function teamRadio(): HTMLInputElement {
  const input = document.querySelector<HTMLInputElement>(
    '[data-testid="share-team"] input[type="radio"]',
  );
  if (!input) throw new Error("no team radio");
  return input;
}

function sendButton(): HTMLButtonElement {
  return document.querySelector<HTMLButtonElement>('[data-testid="share-send"]')!;
}

async function open() {
  const onClose = vi.fn();
  await renderUi(<ShareDialog documentId={DOC} version={3} onClose={onClose} />);
  await settle();
  return onClose;
}

describe("ShareDialog", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    services.relayListShares.mockResolvedValue({ available: true, synced: true, sends: [] });
  });
  afterEach(cleanupUi);

  it("never offers sending to a first-use account, only the fingerprint comparison", async () => {
    useAppStore.setState({ relayStatus: statusWith(makeContact({ verified_by: "first_use" })) });
    await open();
    const radio = personRadio();
    expect(radio.disabled).toBe(true);
    // Clicking the disabled choice selects nothing, and Share stays off.
    await click(radio);
    expect(radio.checked).toBe(false);
    expect(sendButton().disabled).toBe(true);
    // The team's only other member is first use: the team is not offered either.
    expect(teamRadio().disabled).toBe(true);
    expect(document.querySelector('[data-testid="share-team-need-compare"]')).not.toBeNull();

    // The compare step is People's own component.
    await click(document.querySelector('[data-testid="share-compare"]')!);
    expect(document.querySelector('input[aria-label="people_compare_label"]')).not.toBeNull();

    // Even a forced click on Share sends nothing.
    sendButton().disabled = false;
    await click(sendButton());
    await settle();
    expect(services.relayShareDocument).not.toHaveBeenCalled();
  });

  it("unlocks the person as soon as a comparison is recorded", async () => {
    useAppStore.setState({ relayStatus: statusWith(makeContact({ verified_by: "first_use" })) });
    await open();
    expect(personRadio().disabled).toBe(true);
    await actUi(() =>
      useAppStore.setState({ relayStatus: statusWith(makeContact({ verified_by: "compared" })) }),
    );
    expect(personRadio().disabled).toBe(false);
    await click(personRadio());
    expect(sendButton().disabled).toBe(false);
    services.relayShareDocument.mockResolvedValue({
      send_id: "s1",
      share: "t1",
      version: 3,
      sent_to: [{ account_id: SEAN, device_id: "d1", device_name: "Sean's Mac", own_account: false }],
      missed: [],
      tags_truncated: false,
      expires_at: Date.now() + 1000,
    });
    await click(sendButton());
    await settle();
    // The version on screen, the person, and the default 7 days.
    expect(services.relayShareDocument).toHaveBeenCalledWith(DOC, 3, "person", SEAN, 7 * 86_400);
    expect(document.querySelector('[data-testid="share-result"]')?.getAttribute("data-outcome")).toBe(
      "sent",
    );
    // Queued on the relay is not delivery.
    expect(document.body.textContent).toContain("share.result_sent_hint");
  });

  it("does not offer a person whose identity changed", async () => {
    useAppStore.setState({
      relayStatus: statusWith(
        makeContact({
          verified_by: "link",
          status: { state: "identity_changed", pinned_fingerprint: "a", new_fingerprint: "b" },
        }),
      ),
    });
    await open();
    expect(personRadio().disabled).toBe(true);
    expect(document.body.textContent).toContain("people_identity_changed_badge");
  });

  it("shares with a team and shows a share that reached nobody as a failure", async () => {
    useAppStore.setState({
      relayStatus: statusWith(makeContact({ verified_by: "link" }), {
        teams: {
          available: true,
          teams: [makeTeam()],
          unconfirmed: [],
          first_teams: false,
          invites: [],
          contacts: [makeContact({ verified_by: "link" })],
          error: null,
        },
      }),
    });
    await open();
    await click(teamRadio());
    services.relayShareDocument.mockResolvedValue({
      send_id: null,
      share: null,
      version: 3,
      sent_to: [],
      missed: [{ account_id: SEAN, device_id: null, device_name: null, reason: "no_desktops" }],
      tags_truncated: false,
      expires_at: 0,
    });
    await click(sendButton());
    await settle();
    expect(services.relayShareDocument).toHaveBeenCalledWith(DOC, 3, "team", TEAM, 7 * 86_400);
    const result = document.querySelector('[data-testid="share-result"]');
    expect(result?.getAttribute("data-outcome")).toBe("none");
    expect(result?.textContent).toContain("share.result_none");
    expect(result?.textContent).toContain("share.missed_no_desktops");
  });

  it("shows a fixed string for an error, never the core's message", async () => {
    useAppStore.setState({ relayStatus: statusWith(makeContact({ verified_by: "link" })) });
    await open();
    await click(personRadio());
    services.relayShareDocument.mockRejectedValue({ code: "weird", message: "publish secret" });
    await click(sendButton());
    await settle();
    const alert = document.querySelector('[role="alert"]');
    expect(alert?.textContent).toBe("share.error_unknown");
    expect(document.body.textContent).not.toContain("publish secret");
  });

  it("offers Withdraw when the relay did not confirm a share that may be live", async () => {
    useAppStore.setState({ relayStatus: statusWith(makeContact({ verified_by: "link" })) });
    await open();
    await click(personRadio());
    services.relayShareDocument.mockRejectedValue({
      code: "share_unconfirmed",
      message: "x",
      send_id: "s-maybe",
    });
    await click(sendButton());
    await settle();
    expect(document.querySelector('[role="alert"]')?.textContent).toBe(
      "share.error_share_unconfirmed",
    );
    services.relayWithdrawShare.mockResolvedValue({ items_withdrawn: 1, pending_deliveries: 1 });
    await click(document.querySelector('[data-testid="share-withdraw-unconfirmed"]')!);
    await settle();
    expect(services.relayWithdrawShare).toHaveBeenCalledWith("s-maybe");
    expect(document.body.textContent).toContain("share.withdrawn");
  });

  it("lists an unconfirmed send with Withdraw", async () => {
    useAppStore.setState({ relayStatus: statusWith(makeContact()) });
    services.relayListShares.mockResolvedValue({
      available: true,
      synced: false,
      sends: [
        {
          send_id: "s7",
          share: "t7",
          document_id: DOC,
          version: 3,
          target: { kind: "own_devices" },
          recipients: 1,
          created_at: 1,
          expires_at: Date.now() + 1000,
          state: "unconfirmed",
          pending_devices: null,
        },
      ],
    });
    await open();
    expect(document.body.textContent).toContain("share.send_state_unconfirmed");
    expect(buttonByText("share.withdraw")).toBeTruthy();
  });

  it("shows the sends list as loading while it waits behind a share in flight", async () => {
    useAppStore.setState({ relayStatus: statusWith(makeContact()) });
    services.relayListShares.mockReturnValue(new Promise(() => {}));
    await open();
    expect(document.querySelector('[data-testid="share-sends"]')?.textContent).toContain(
      "loading_label",
    );
    // The form is not blocked by it.
    expect(personRadio().disabled).toBe(false);
  });

  it("says sharing is off when the relay does not offer the mailbox", async () => {
    useAppStore.setState({
      relayStatus: statusWith(makeContact(), { relay: makeDiscovery({ mailbox: false }) }),
    });
    await open();
    expect(document.body.textContent).toContain("share.unavailable");
    expect(document.querySelector('[data-testid="share-send"]')).toBeNull();
  });

  it("withdraws a send after saying fetched copies cannot be recalled", async () => {
    useAppStore.setState({ relayStatus: statusWith(makeContact()) });
    services.relayListShares.mockResolvedValue({
      available: true,
      synced: true,
      sends: [
        {
          send_id: "s9",
          share: "t9",
          document_id: DOC,
          version: 2,
          target: { kind: "person", account_id: SEAN },
          recipients: 1,
          created_at: 1,
          expires_at: Date.now() + 1000,
          state: "posted",
          pending_devices: 1,
        },
      ],
    });
    services.relayWithdrawShare.mockResolvedValue({ items_withdrawn: 1, pending_deliveries: 1 });
    await open();
    await click(buttonByText("share.withdraw"));
    expect(document.body.textContent).toContain("share.withdraw_confirm");
    await click(document.querySelector('[data-testid="share-withdraw-confirm"]')!);
    await settle();
    expect(services.relayWithdrawShare).toHaveBeenCalledWith("s9");
    expect(document.body.textContent).toContain("share.withdrawn");
  });
});
