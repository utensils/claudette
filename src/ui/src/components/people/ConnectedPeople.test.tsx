// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanupUi, renderUi } from "../ui/test-render";
import type { RelayPeople, RelayPersonGrant, RelaySessionSummary } from "../../types/relay";
import type { RelayInviteProposal } from "../../types/relay";
import { KIM, NEW_FP, SEAN, SEAN_FP, TEAM, makePeople, makeTeamsStatus } from "./peopleFixtures";
import { buttonByText, buttonsByText, choose, click, settle, typeInto } from "./testUtils";

const services = vi.hoisted(() => ({
  relayAnswerJoinRequest: vi.fn(() => Promise.resolve()),
  relayConfirmInviteGrant: vi.fn<(...args: unknown[]) => Promise<unknown>>(() => Promise.resolve()),
  relayDismissProposal: vi.fn(() => Promise.resolve(true)),
  relayEndSession: vi.fn(() => Promise.resolve()),
  relayRemovePerson: vi.fn(() => Promise.resolve()),
  relaySetAskBeforeJoin: vi.fn(() => Promise.resolve()),
  relaySetPersonRole: vi.fn(() => Promise.resolve()),
}));
vi.mock("../../services/tauri", () => services);
vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) => (opts ? `${key}:${JSON.stringify(opts)}` : key),
  }),
}));

import { ConnectedPeople } from "./ConnectedPeople";

function grant(scope: RelayPersonGrant["scope"], role: RelayPersonGrant["role"] = "viewer"): RelayPersonGrant {
  return {
    relay_origin: "o",
    account_id: SEAN,
    account_fingerprint: SEAN_FP,
    display_name: "Sean",
    role,
    scope,
    created_at: "",
    updated_at: "",
  };
}

const session: RelaySessionSummary = {
  session_id: "s1",
  guest_device_id: "sean-mac",
  guest_account_id: SEAN,
  device_name: "Sean's Mac",
  device_fingerprint: "f",
  account_fingerprint: SEAN_FP,
  role: "viewer",
  scope: { kind: "machine" },
  own_account: false,
  attached: true,
  transport: "pipe",
  started_at_ms: 1,
};

async function render(people: RelayPeople, refresh = vi.fn()) {
  const r = await renderUi(
    <ConnectedPeople status={makeTeamsStatus()} people={people} refresh={refresh} />,
  );
  return { c: r.container, refresh };
}

function roleSelect(c: HTMLElement): HTMLSelectElement {
  return c.querySelector<HTMLSelectElement>('[data-testid="people-grant"] select')!;
}

describe("ConnectedPeople", () => {
  beforeEach(() => vi.clearAllMocks());
  afterEach(cleanupUi);

  it("changes a whole-machine grant's role and ends a session", async () => {
    const { c, refresh } = await render(
      makePeople({ grants: [grant({ kind: "whole_machine" })], connected: [session] }),
    );
    expect([...roleSelect(c).options].map((o) => o.value)).toEqual(["viewer", "collaborator", "approver", "operator", "owner"]);
    await choose(roleSelect(c), "operator");
    await settle();
    expect(services.relaySetPersonRole).toHaveBeenCalledWith(SEAN, "operator");
    expect(refresh).toHaveBeenCalled();
    await click(buttonByText("people_end_session"));
    await settle();
    expect(services.relayEndSession).toHaveBeenCalledWith("s1");
  });

  it("offers only Viewer on a scoped grant", async () => {
    const { c } = await render(
      makePeople({ grants: [grant({ kind: "targets", targets: [{ kind: "workspace", id: "w1" }] })] }),
    );
    expect([...roleSelect(c).options].map((o) => o.value)).toEqual(["viewer"]);
    expect(c.textContent).toContain("people_viewer_cap");
  });

  it("removes a person only after confirming", async () => {
    await render(makePeople({ grants: [grant({ kind: "whole_machine" })] }));
    await click(buttonByText("people_remove"));
    expect(services.relayRemovePerson).not.toHaveBeenCalled();
    const confirm = buttonsByText("people_remove");
    await click(confirm[confirm.length - 1]);
    await settle();
    expect(services.relayRemovePerson).toHaveBeenCalledWith(SEAN);
  });

  it("toggles ask-before-join and answers a waiting request", async () => {
    const { c } = await render(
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
    await click(c.querySelector('[role="switch"]')!);
    await settle();
    expect(services.relaySetAskBeforeJoin).toHaveBeenCalledWith(true);
    await click(buttonByText("people_approve"));
    await settle();
    expect(services.relayAnswerJoinRequest).toHaveBeenCalledWith("r1", true);
  });

  const proposal = (overrides: Partial<RelayInviteProposal> = {}): RelayInviteProposal => ({
    invite_id: "i1",
    role: "viewer",
    scope: { kind: "whole_machine" },
    expires_at_ms: Date.now() + 60_000,
    team_id: TEAM,
    target_account_id: SEAN,
    prior_member_ids: null,
    ...overrides,
  });
  const card = () => document.querySelector('[data-testid="people-confirm-grant"]');
  const fingerprintInput = () =>
    document.querySelector<HTMLInputElement>('[data-testid="people-confirm-fingerprint"]')!;

  it("confirms a targeted invite only with the fingerprint the host typed", async () => {
    await render(makePeople({ proposals: [proposal()] }));
    expect(card()?.textContent).toContain("people_confirm_grant_targeted");
    expect(card()?.textContent).toContain("people_name_unverified");
    // The fingerprint is not shown to click through: the host types it.
    expect(card()?.textContent).not.toContain(SEAN_FP);
    expect(buttonByText("people_confirm_grant_action").disabled).toBe(true);
    await typeInto(fingerprintInput(), ` ${SEAN_FP} `);
    await click(buttonByText("people_confirm_grant_action"));
    await settle();
    expect(services.relayConfirmInviteGrant).toHaveBeenCalledWith("i1", SEAN, SEAN_FP, "Sean");
  });

  it("sends core the fingerprint typed, never the pinned one, for it to compare", async () => {
    await render(makePeople({ proposals: [proposal()] }));
    await typeInto(fingerprintInput(), NEW_FP);
    await click(buttonByText("people_confirm_grant_action"));
    await settle();
    expect(services.relayConfirmInviteGrant).toHaveBeenCalledWith("i1", SEAN, NEW_FP, "Sean");
  });

  it("words a link proposal as someone in the team who may have used it", async () => {
    await render(makePeople({ proposals: [proposal({ target_account_id: null, prior_member_ids: [KIM] })] }));
    expect(card()?.textContent).toContain("people_confirm_grant_link");
    expect(card()?.textContent).toContain('"team":"Platform"');
    expect(card()?.textContent).toContain("people_name_unverified");
  });

  it("never offers a link to someone who was in the team when it was made", async () => {
    await render(
      makePeople({ proposals: [proposal({ target_account_id: null, prior_member_ids: [KIM, SEAN] })] }),
    );
    expect(card()).toBeNull();
  });

  it("dismisses a proposal without granting", async () => {
    await render(makePeople({ proposals: [proposal()] }));
    await click(buttonByText("people_dismiss"));
    await settle();
    expect(services.relayDismissProposal).toHaveBeenCalledWith("i1");
    expect(services.relayConfirmInviteGrant).not.toHaveBeenCalled();
  });

  it("shows a refused confirmation through its error code", async () => {
    services.relayConfirmInviteGrant.mockRejectedValueOnce({
      code: "proposal_existing_member",
      message: "already a member",
    });
    const { c } = await render(makePeople({ proposals: [proposal()] }));
    await typeInto(fingerprintInput(), SEAN_FP);
    await click(buttonByText("people_confirm_grant_action"));
    await settle();
    expect(c.textContent).toContain("relay_error_proposal_existing_member");
    expect(c.textContent).not.toContain("already a member");
  });

  it("labels a session's transport", async () => {
    const { c } = await render(
      makePeople({ grants: [grant({ kind: "whole_machine" })], connected: [session] }),
    );
    expect(c.textContent).toContain('"transport":"people_transport_pipe"');
  });

  it("narrows to the people who can see one workspace", async () => {
    const other = { ...session, session_id: "s2", scope: { kind: "granted" as const, workspaces: ["w2"], repositories: [] } };
    const { c } = await renderUi(
      <ConnectedPeople
        status={makeTeamsStatus()}
        people={makePeople({
          grants: [grant({ kind: "targets", targets: [{ kind: "workspace", id: "w2" }] })],
          connected: [other],
        })}
        refresh={vi.fn()}
        filter={{ workspaceId: "w1", repositoryId: null }}
      />,
    ).then((r) => ({ c: r.container }));
    expect(c.textContent).toContain("people_nobody");
  });
});
