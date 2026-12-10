// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanupUi, renderUi } from "../ui/test-render";
import { useAppStore } from "../../stores/useAppStore";
import { makeStatus } from "../relay/relayTestFixtures";
import type { RelayStatus } from "../../types/relay";
import {
  NEW_FP,
  SEAN,
  SEAN_FP,
  TEAM,
  makeContact,
  makePeople,
  makeTeamsStatus,
} from "./peopleFixtures";
import { buttonByText, click, settle, typeInto } from "./testUtils";

const services = vi.hoisted(() => ({
  relayListPeople: vi.fn(),
  relayReverifyContact: vi.fn(),
  relayAcceptInvite: vi.fn(),
  relayDeclineInvite: vi.fn(),
  relayCompareFingerprint: vi.fn(),
  relaySetAskBeforeJoin: vi.fn(),
  relayForgetBinding: vi.fn(),
}));
vi.mock("../../services/tauri", () => services);
const actions = vi.hoisted(() => ({
  connectRelayContact: vi.fn(() => Promise.resolve()),
  disconnectRelayDevice: vi.fn(() => Promise.resolve()),
}));
vi.mock("../sidebar/relayConnectionActions", () => actions);
const events = vi.hoisted(() => ({ listen: vi.fn(() => Promise.resolve(() => undefined)) }));
vi.mock("@tauri-apps/api/event", () => events);
vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) => (opts ? `${key}:${JSON.stringify(opts)}` : key),
  }),
}));

import { PeopleSection } from "./PeopleSection";

async function render(status: RelayStatus) {
  useAppStore.setState({ relayStatus: status });
  return (await renderUi(<PeopleSection />)).container;
}

const changed = makeContact({
  status: { state: "identity_changed", pinned_fingerprint: SEAN_FP, new_fingerprint: NEW_FP },
});

describe("PeopleSection", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    services.relayListPeople.mockResolvedValue(makePeople());
    useAppStore.setState({ relayPeople: null, activeRemoteIds: [], relayConnectingIds: [] });
  });
  afterEach(async () => {
    await cleanupUi();
    vi.restoreAllMocks();
  });

  it("renders, invokes and schedules nothing while the relay is off or not enrolled", async () => {
    const interval = vi.spyOn(window, "setInterval");
    for (const status of [
      makeStatus({ enabled: false, phase: "off" }),
      makeStatus({ phase: "not_started" }),
      makeStatus(), // enrolled, but this relay offers no teams
    ]) {
      const c = await render(status);
      expect(c.innerHTML).toBe("");
      await cleanupUi();
    }
    expect(services.relayListPeople).not.toHaveBeenCalled();
    expect(events.listen).not.toHaveBeenCalled();
    expect(interval).not.toHaveBeenCalled();
  });

  it("lists teammates by team with presence, verified_by and their fingerprint", async () => {
    const c = await render(makeTeamsStatus());
    await settle();
    expect(services.relayListPeople).toHaveBeenCalledTimes(1);
    expect(c.textContent).toContain("Platform");
    const rows = c.querySelectorAll('[data-testid="people-teammate"]');
    expect(rows).toHaveLength(1);
    expect(rows[0].textContent).toContain("Sean");
    expect(rows[0].querySelector('[role="img"]')?.getAttribute("aria-label")).toBe("people_online");
    const badge = c.querySelector<HTMLElement>('[data-testid="people-verified-by"]');
    expect(badge?.textContent).toBe("people_verified_link");
    expect(badge?.title).toBe("people_verified_link_hint");
    const hintId = badge?.getAttribute("aria-describedby");
    expect(hintId).toBeTruthy();
    expect(document.getElementById(hintId!)?.textContent).toBe("people_verified_link_hint");
    await click(buttonByText("Sean"));
    expect(c.querySelector('[data-testid="people-fingerprint"]')?.textContent).toBe(SEAN_FP);
    const open = c.querySelector<HTMLButtonElement>('[data-testid="people-connect"]');
    expect(open?.disabled).toBe(false);
    await click(open!);
    expect(actions.connectRelayContact).toHaveBeenCalledWith(SEAN, "sean-mac");
  });

  it("blocks connecting while an identity changed, until the new fingerprint is accepted", async () => {
    services.relayReverifyContact.mockResolvedValue(undefined);
    const c = await render(makeTeamsStatus(changed));
    await settle();
    const warning = c.querySelector('[data-testid="people-key-change"]');
    expect(warning?.getAttribute("role")).toBe("alert");
    expect(warning?.textContent).toContain(SEAN_FP);
    expect(c.querySelector('[data-testid="people-new-fingerprint"]')?.textContent).toBe(NEW_FP);
    const open = c.querySelector<HTMLButtonElement>('[data-testid="people-connect"]');
    expect(open?.disabled).toBe(true);
    expect(open?.title).toBe("people_blocked_identity");
    await click(open!);
    expect(actions.connectRelayContact).not.toHaveBeenCalled();

    const accept = buttonByText("people_key_change_accept");
    expect(accept.disabled).toBe(true); // nothing typed: nothing accepted
    await typeInto(warning!.querySelector("input")!, NEW_FP);
    await click(accept);
    expect(services.relayReverifyContact).toHaveBeenCalledWith(SEAN, NEW_FP);
  });

  it("accepts and declines incoming invites, showing a known inviter's fingerprint", async () => {
    services.relayAcceptInvite.mockResolvedValue({
      team_id: TEAM,
      name: "Platform",
      inviter_account_id: SEAN,
      inviter_display_name: "Sean",
      inviter_fingerprint: SEAN_FP,
      inviter_verified: true,
    });
    services.relayDeclineInvite.mockResolvedValue(undefined);
    const invite = (id: string) => ({
      invite_id: id,
      team_id: TEAM,
      name: "Platform",
      inviter: { account_id: SEAN, display_name: "Sean" },
    });
    const base = makeTeamsStatus();
    const c = await render({ ...base, teams: { ...base.teams, invites: [invite("a"), invite("b")] } });
    await settle();
    const invites = c.querySelector('[data-testid="people-invites"]');
    expect(invites?.textContent).toContain(SEAN_FP);
    await click(invites!.querySelectorAll("button")[0]); // decline the first
    await settle();
    expect(services.relayDeclineInvite).toHaveBeenCalledWith("a");
    await click(buttonByText("people_accept"));
    await settle();
    expect(services.relayAcceptInvite).toHaveBeenCalledWith("a");
    expect(c.querySelector('[data-testid="people-joined"]')?.textContent).toContain(SEAN_FP);
  });

  it("asks to compare when an invite's inviter is not pinned yet", async () => {
    const base = makeTeamsStatus();
    const c = await render({
      ...base,
      teams: {
        ...base.teams,
        contacts: [],
        invites: [
          { invite_id: "a", team_id: TEAM, name: "Platform", inviter: { account_id: SEAN, display_name: "Sean" } },
        ],
      },
    });
    await settle();
    expect(c.querySelector('[data-testid="people-invites"]')?.textContent).toContain(
      "people_invite_unverified",
    );
  });

  it("opens the host's people when someone waits to join", async () => {
    services.relayListPeople.mockResolvedValue(
      makePeople({
        join_requests: [
          {
            id: "r1",
            account_id: SEAN,
            display_name: "Sean",
            account_fingerprint: SEAN_FP,
            device_name: "Sean's Mac",
            device_fingerprint: "f",
            role: "viewer",
            requested_at_ms: 1,
          },
        ],
      }),
    );
    const c = await render(makeTeamsStatus());
    await settle();
    expect(c.querySelector('[data-testid="people-join-request"]')?.textContent).toContain(SEAN_FP);
  });

  it("shows both fingerprints for a teammate a link's fingerprint refuses, and forgets it for a typed one", async () => {
    services.relayForgetBinding.mockResolvedValue(true);
    const refused = makeContact({
      fingerprint: null,
      verified_by: null,
      status: {
        state: "refused",
        code: "mismatch",
        message: "fingerprint mismatch",
        bound_fingerprint: NEW_FP,
        served_fingerprint: SEAN_FP,
      },
    });
    const c = await render(makeTeamsStatus(refused));
    await settle();
    await click(buttonByText("Sean"));
    const conflict = c.querySelector('[data-testid="people-binding-conflict"]');
    expect(conflict?.textContent).toContain(NEW_FP);
    expect(conflict?.textContent).toContain(SEAN_FP);
    expect(conflict?.textContent).toContain("people_binding_served");
    expect(services.relayForgetBinding).not.toHaveBeenCalled();
    await typeInto(c.querySelector<HTMLInputElement>('[data-testid="people-forget-fingerprint"]')!, SEAN_FP);
    await click(buttonByText("people_forget_link_fp"));
    await settle();
    expect(services.relayForgetBinding).toHaveBeenCalledWith(SEAN, SEAN_FP);
  });

  it("shows why a forget changed nothing when the typed fingerprint is the link's", async () => {
    services.relayForgetBinding.mockRejectedValue({ code: "served_key_differs", message: "differs" });
    const refused = makeContact({
      fingerprint: null,
      verified_by: null,
      status: {
        state: "refused",
        code: "mismatch",
        message: "fingerprint mismatch",
        bound_fingerprint: NEW_FP,
        served_fingerprint: SEAN_FP,
      },
    });
    const c = await render(makeTeamsStatus(refused));
    await settle();
    await click(buttonByText("Sean"));
    await typeInto(c.querySelector<HTMLInputElement>('[data-testid="people-forget-fingerprint"]')!, NEW_FP);
    await click(buttonByText("people_forget_link_fp"));
    await settle();
    expect(services.relayForgetBinding).toHaveBeenCalledWith(SEAN, NEW_FP);
    const conflict = c.querySelector('[data-testid="people-binding-conflict"]');
    expect(conflict?.querySelector('[data-testid="people-forget-error"]')?.textContent).toBe("relay_error_served_key_differs");
  });

  it("shows both fingerprints when a targeted accept hits a link's binding", async () => {
    services.relayAcceptInvite.mockRejectedValue({
      code: "identity_changed",
      message: "fingerprint mismatch",
      fingerprints: { bound: NEW_FP, served: SEAN_FP },
    });
    services.relayForgetBinding.mockResolvedValue(true);
    const base = makeTeamsStatus();
    const c = await render({
      ...base,
      teams: {
        ...base.teams,
        contacts: [],
        invites: [
          { invite_id: "a", team_id: TEAM, name: "Platform", inviter: { account_id: SEAN, display_name: "Sean" } },
        ],
      },
    });
    await settle();
    await click(buttonByText("people_accept"));
    await settle();
    const conflict = c.querySelector('[data-testid="people-binding-conflict"]');
    expect(conflict?.textContent).toContain(NEW_FP);
    expect(conflict?.textContent).toContain(SEAN_FP);
    await typeInto(c.querySelector<HTMLInputElement>('[data-testid="people-forget-fingerprint"]')!, SEAN_FP);
    await click(buttonByText("people_forget_link_fp"));
    await settle();
    expect(services.relayForgetBinding).toHaveBeenCalledWith(SEAN, SEAN_FP);
    expect(c.querySelector('[data-testid="people-binding-conflict"]')).toBeNull();
  });

  it("labels Manage from what is shown, and hides even while someone waits", async () => {
    const request = {
      id: "r1",
      account_id: SEAN,
      display_name: "Sean",
      account_fingerprint: SEAN_FP,
      device_name: "Sean's Mac",
      device_fingerprint: "f",
      role: "viewer" as const,
      requested_at_ms: 1,
    };
    services.relayListPeople.mockResolvedValue(makePeople({ join_requests: [request] }));
    const c = await render(makeTeamsStatus());
    await settle();
    const toggle = buttonByText("people_hide");
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    await click(toggle);
    expect(c.querySelector('[data-testid="connected-people"]')).toBeNull();
    const manage = buttonByText("people_manage");
    expect(manage.getAttribute("aria-expanded")).toBe("false");
    await click(manage);
    expect(c.querySelector('[data-testid="connected-people"]')).not.toBeNull();
    expect(buttonByText("people_hide").getAttribute("aria-expanded")).toBe("true");
  });
});
