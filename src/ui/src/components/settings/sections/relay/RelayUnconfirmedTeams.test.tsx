// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../../../ui/test-render";
import type { RelayTeamsSnapshot, RelayUnconfirmedTeam } from "../../../../types/relay";

const services = vi.hoisted(() => ({
  relayConfirmTeams: vi.fn(() => Promise.resolve()),
  relayLeaveTeam: vi.fn(() => Promise.resolve()),
}));
vi.mock("../../../../services/tauri", () => services);
vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, values?: Record<string, string>) => [key, ...Object.values(values ?? {})].join(" "),
    i18n: { language: "en" },
  }),
}));

import { RelayUnconfirmedTeams } from "./RelayUnconfirmedTeams";

const platform: RelayUnconfirmedTeam = { team_id: "t1", name: "Platform", owner_name: "Sean", owned: false, only_member: false };
const design: RelayUnconfirmedTeam = { team_id: "t2", name: "Design", owner_name: null, owned: false, only_member: false };

const run = vi.fn(async (_name: string, action: () => Promise<unknown>) => {
  await action();
  return true;
});

async function render(unconfirmed: RelayUnconfirmedTeam[], firstTeams = false, busy: string | null = null) {
  const teams: RelayTeamsSnapshot = {
    available: true,
    teams: [],
    unconfirmed,
    first_teams: firstTeams,
    invites: [],
    contacts: [],
    error: null,
  };
  return (await renderUi(<RelayUnconfirmedTeams teams={teams} run={run} busy={busy} />)).container;
}

function button(container: HTMLElement, name: string): HTMLButtonElement {
  const named = (b: HTMLButtonElement) => (b.getAttribute("aria-label") ?? b.textContent) === name;
  const found = [...container.querySelectorAll("button")].find(named);
  if (!found) throw new Error(`no button ${name}`);
  return found;
}

beforeEach(() => vi.clearAllMocks());
afterEach(cleanupUi);

describe("RelayUnconfirmedTeams", () => {
  it("shows nothing when no team waits", async () => {
    expect((await render([], true)).textContent).toBe("");
  });

  it("says why a team is here and names it with its owner", async () => {
    const c = await render([platform, design]);
    expect(c.textContent).toContain("relay_unconfirmed_desc");
    expect(c.textContent).toContain("Platform");
    expect(c.textContent).toContain("relay_unconfirmed_owner Sean");
    expect(c.textContent).toContain("relay_unconfirmed_no_owner");
  });

  it.each([
    { owned: true, only_member: false, says: "relay_unconfirmed_own" },
    { owned: true, only_member: true, says: "relay_unconfirmed_own_alone" },
    { owned: false, only_member: true, says: "relay_unconfirmed_owner Sean" },
  ])("says what leaving does to a team the user owns: $says", async ({ says, ...team }) => {
    const c = await render([{ ...platform, ...team }]);
    const shown = c.textContent?.match(/relay_unconfirmed_own(_alone|er Sean)?/)?.[0];
    expect(shown).toBe(says);
  });

  it("confirms only the team whose button was pressed", async () => {
    const c = await render([platform, design]);
    await actUi(() => button(c, "relay_unconfirmed_confirm_aria Design").click());
    expect(services.relayConfirmTeams.mock.calls).toEqual([[["t2"]]]);
    expect(services.relayLeaveTeam).not.toHaveBeenCalled();
  });

  it("leaves the team whose button was pressed", async () => {
    const c = await render([platform, design]);
    await actUi(() => button(c, "relay_unconfirmed_leave_aria Platform").click());
    expect(services.relayLeaveTeam.mock.calls).toEqual([["t1"]]);
    expect(services.relayConfirmTeams).not.toHaveBeenCalled();
  });

  it("offers one confirmation for the first teams of a new device, with their names", async () => {
    const c = await render([platform, design], true);
    expect(c.textContent).toContain("relay_unconfirmed_all_desc Platform, Design");
    await actUi(() => button(c, "relay_unconfirmed_confirm_all").click());
    expect(services.relayConfirmTeams.mock.calls).toEqual([[["t1", "t2"]]]);
  });

  it("offers it neither for later teams nor for a single one", async () => {
    expect((await render([platform, design], false)).textContent).not.toContain("confirm_all");
    await cleanupUi();
    expect((await render([platform], true)).textContent).not.toContain("confirm_all");
  });

  it("disables every button while an action runs", async () => {
    const c = await render([platform, design], true, "confirm-teams");
    const buttons = [...c.querySelectorAll("button")];
    expect(buttons).toHaveLength(5);
    expect(buttons.every((b) => b.disabled)).toBe(true);
  });
});
