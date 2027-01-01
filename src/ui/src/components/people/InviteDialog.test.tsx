// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import { useAppStore } from "../../stores/useAppStore";
import { SEAN, TEAM, makeTeamsStatus } from "./peopleFixtures";
import { buttonByText, choose, click, settle, typeInto } from "./testUtils";

const services = vi.hoisted(() => ({
  relayCreateTeam: vi.fn(),
  relayInvite: vi.fn(),
  relayShareDevice: vi.fn(),
}));
vi.mock("../../services/tauri", () => services);
const clipboard = vi.hoisted(() => ({ writeText: vi.fn(() => Promise.resolve()) }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => clipboard);
vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) => (opts ? `${key}:${JSON.stringify(opts)}` : key),
  }),
}));

import { InviteDialog } from "./InviteDialog";

const SECRET = "https://relay.example/join#v=2&k=SECRETKEY123&fp=abc&a=x&t=y";

function roleOptions(): string[] {
  const select = document.querySelector<HTMLSelectElement>('[data-testid="people-role"]');
  return [...(select?.options ?? [])].map((o) => o.value);
}

function radio(label: string): HTMLElement {
  const r = [...document.querySelectorAll<HTMLElement>('[role="radio"]')].find(
    (x) => x.textContent?.trim() === label,
  );
  if (!r) throw new Error(`no radio ${label}`);
  return r;
}

async function open() {
  const onClose = vi.fn();
  await renderUi(<InviteDialog status={makeTeamsStatus()} onClose={onClose} />);
  return onClose;
}

describe("InviteDialog", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    services.relayShareDevice.mockResolvedValue(undefined);
    services.relayInvite.mockResolvedValue({
      invite_id: "i1",
      team_id: TEAM,
      url: SECRET,
      expires_at_ms: 1,
    });
    useAppStore.setState({
      repositories: [{ id: "r1", name: "claudette", remote_connection_id: null }],
      workspaces: [],
    } as unknown as Parameters<typeof useAppStore.setState>[0]);
  });
  afterEach(cleanupUi);

  it("offers Viewer only for chosen workspaces or repositories, and says why", async () => {
    await open();
    expect(roleOptions()).toEqual(["viewer"]);
    expect(document.querySelector('[data-testid="people-viewer-cap"]')).not.toBeNull();
    // Nothing chosen yet: nothing to send.
    expect(buttonByText("people_invite_create_link").disabled).toBe(true);

    await click(radio("people_scope_machine"));
    expect(roleOptions()).toEqual(["viewer", "collaborator", "approver", "operator", "owner"]);
    expect(document.querySelector('[data-testid="people-viewer-cap"]')).toBeNull();
    await choose(document.querySelector('[data-testid="people-role"]')!, "operator");

    // Back to chosen targets: the role drops to Viewer.
    await click(radio("people_scope_targets"));
    expect(roleOptions()).toEqual(["viewer"]);
    expect(document.querySelector<HTMLSelectElement>('[data-testid="people-role"]')?.value).toBe(
      "viewer",
    );
    await click(document.querySelector<HTMLInputElement>('[data-testid="people-targets"] input')!);
    await click(buttonByText("people_invite_create_link"));
    await settle();
    expect(services.relayInvite).toHaveBeenCalledWith(TEAM, null, "viewer", {
      kind: "targets",
      targets: [{ kind: "repository", id: "r1" }],
    });
  });

  it("shows a created link once, copies it only on request and never stores it", async () => {
    const onClose = await open();
    await click(radio("people_scope_machine"));
    await click(buttonByText("people_invite_create_link"));
    await settle();
    expect(services.relayShareDevice).toHaveBeenCalledWith(TEAM, true);
    const shown = document.querySelector<HTMLInputElement>('[data-testid="people-invite-link"]');
    expect(shown?.value).toBe(SECRET);
    expect(shown?.readOnly).toBe(true);
    expect(clipboard.writeText).not.toHaveBeenCalled();

    // The secret is in no persisted or shared state.
    expect(JSON.stringify(useAppStore.getState())).not.toContain("SECRETKEY123");
    for (let i = 0; i < localStorage.length; i++) {
      expect(localStorage.getItem(localStorage.key(i)!)).not.toContain("SECRETKEY123");
    }

    await click(buttonByText("people_invite_copy"));
    await settle();
    expect(clipboard.writeText).toHaveBeenCalledWith(SECRET);
    await click(buttonByText("people_done"));
    expect(onClose).toHaveBeenCalled();
  });

  it("asks before Escape or the backdrop drops a link that was never copied", async () => {
    const onClose = await open();
    await click(radio("people_scope_machine"));
    await click(buttonByText("people_invite_create_link"));
    await settle();
    await actUi(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    });
    expect(onClose).not.toHaveBeenCalled();
    expect(document.querySelector('[data-testid="people-invite-close-uncopied"]')).not.toBeNull();
    await click(buttonByText("people_cancel"));
    expect(document.querySelector('[data-testid="people-invite-link"]')).not.toBeNull();
    await click(document.querySelector('[role="dialog"]')!.parentElement!);
    await click(buttonByText("people_invite_close_anyway"));
    expect(onClose).toHaveBeenCalled();
  });

  it("focuses the team first and reuses a team it created when a later step fails", async () => {
    services.relayCreateTeam.mockResolvedValue("new-team");
    services.relayInvite.mockRejectedValueOnce({ code: "unreachable", message: "x" });
    await renderUi(
      <InviteDialog
        status={makeTeamsStatus(undefined, {
          teams: { available: true, teams: [], unconfirmed: [], first_teams: false, invites: [], contacts: [], error: null },
        })}
        onClose={vi.fn()}
      />,
    );
    expect(document.activeElement?.id).toBe("people-team");
    await typeInto(document.querySelector<HTMLInputElement>('input[aria-label="people_team_name"]')!, "Home");
    await click(radio("people_scope_machine"));
    await click(buttonByText("people_invite_create_link"));
    await settle();
    expect(document.body.textContent).toContain("relay_error_unreachable");
    await click(buttonByText("people_invite_create_link"));
    await settle();
    expect(services.relayCreateTeam).toHaveBeenCalledTimes(1);
    expect(services.relayInvite).toHaveBeenLastCalledWith("new-team", null, "viewer", {
      kind: "whole_machine",
    });
  });

  it("invites a known teammate without a link", async () => {
    services.relayInvite.mockResolvedValue({ invite_id: "i2", team_id: TEAM, url: null, expires_at_ms: 1 });
    await open();
    await click(radio("people_invite_by_person"));
    await choose(document.querySelector<HTMLSelectElement>('select[aria-label="people_invite_person"]')!, SEAN);
    await click(radio("people_scope_machine"));
    await click(buttonByText("people_invite_send"));
    await settle();
    expect(services.relayInvite).toHaveBeenCalledWith(TEAM, SEAN, "viewer", { kind: "whole_machine" });
    expect(document.querySelector('[data-testid="people-invite-link"]')).toBeNull();
    expect(document.body.textContent).toContain("people_invite_sent");
  });

  it("says so when there is nothing to choose", async () => {
    useAppStore.setState({ repositories: [], workspaces: [] } as unknown as Parameters<
      typeof useAppStore.setState
    >[0]);
    await open();
    expect(document.querySelector('[data-testid="people-targets"]')?.textContent).toBe(
      "people_scope_none",
    );
    expect(buttonByText("people_invite_create_link").disabled).toBe(true);
  });

  it("shows the core's Viewer-cap refusal", async () => {
    services.relayInvite.mockRejectedValue({ code: "scoped_role_too_high", message: "no" });
    await open();
    await click(radio("people_scope_machine"));
    await click(buttonByText("people_invite_create_link"));
    await settle();
    expect(document.body.textContent).toContain("relay_error_scoped_role_too_high");
  });
});
