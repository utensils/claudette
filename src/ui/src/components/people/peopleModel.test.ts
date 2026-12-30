import { describe, expect, it } from "vitest";
import type { RelayGrantScope, RelayLinkPreview, RelaySessionSummary } from "../../types/relay";
import { makeStatus } from "../relay/relayTestFixtures";
import {
  ALL_ROLES,
  bindingConflict,
  clampRole,
  connectedToWorkspace,
  contactBlock,
  identityChanges,
  onlineCount,
  proposalsFor,
  rolesForScope,
  scopeIsValid,
  showPeople,
  shouldLoadPeople,
  teamGroups,
} from "./peopleModel";
import {
  KIM,
  NEW_FP,
  SEAN,
  SEAN_FP,
  TEAM,
  makeContact,
  makePeople,
  makeTeamsStatus,
} from "./peopleFixtures";

const scoped: RelayGrantScope = { kind: "targets", targets: [{ kind: "workspace", id: "w1" }] };
const whole: RelayGrantScope = { kind: "whole_machine" };

describe("peopleModel", () => {
  it("shows People only once enrolled on a relay with teams", () => {
    expect(showPeople(null)).toBe(false);
    expect(showPeople(makeStatus({ enabled: false, phase: "off" }))).toBe(false);
    expect(showPeople(makeStatus())).toBe(false); // teams unavailable
    expect(showPeople(makeTeamsStatus())).toBe(true);
    expect(showPeople(makeTeamsStatus(makeContact(), { phase: "signed_out" }))).toBe(false);
    expect(shouldLoadPeople(makeStatus({ enabled: false, phase: "off" }))).toBe(false);
    expect(shouldLoadPeople(makeStatus({ phase: "not_started" }))).toBe(false);
  });

  it("offers Viewer only for chosen workspaces or repositories (D67)", () => {
    expect(rolesForScope(scoped)).toEqual(["viewer"]);
    expect(rolesForScope(whole)).toEqual(ALL_ROLES);
    expect(clampRole("operator", scoped)).toBe("viewer");
    expect(clampRole("operator", whole)).toBe("operator");
    expect(scopeIsValid({ kind: "targets", targets: [] })).toBe(false);
    expect(scopeIsValid(scoped)).toBe(true);
    expect(scopeIsValid(whole)).toBe(true);
  });

  it("blocks connecting while an identity changed, a log is refused or unknown", () => {
    expect(contactBlock(makeContact())).toBeNull();
    expect(
      contactBlock(
        makeContact({
          status: { state: "identity_changed", pinned_fingerprint: SEAN_FP, new_fingerprint: NEW_FP },
        }),
      ),
    ).toBe("identity_changed");
    expect(contactBlock(makeContact({ status: { state: "refused", code: "x", message: "m" } }))).toBe(
      "refused",
    );
    expect(contactBlock(undefined)).toBe("unavailable");
  });

  it("groups teammates by team without this account, with presence", () => {
    const groups = teamGroups(makeTeamsStatus());
    expect(groups).toHaveLength(1);
    expect(groups[0].teammates.map((m) => m.accountId)).toEqual([SEAN]);
    expect(groups[0].teammates[0].online).toBe(true);
    expect(groups[0].teammates[0].devices.map((d) => d.device_id)).toEqual(["sean-mac"]);
    expect(onlineCount(groups)).toBe(1);
  });

  it("lists every identity change", () => {
    const changed = makeContact({
      status: { state: "identity_changed", pinned_fingerprint: SEAN_FP, new_fingerprint: NEW_FP },
    });
    expect(identityChanges(makeTeamsStatus(changed))).toEqual([changed]);
    expect(identityChanges(makeTeamsStatus())).toEqual([]);
  });

  it("matches open proposals to a teammate who joined: targeted first, none once granted", () => {
    const now = 1000;
    const p = (
      id: string,
      target: string | null,
      expires = 5000,
      team: string | null = TEAM,
      prior: string[] | null = target === null ? [KIM] : null,
    ) => ({
      invite_id: id,
      role: "viewer" as const,
      scope: whole,
      expires_at_ms: expires,
      team_id: team,
      target_account_id: target,
      prior_member_ids: prior,
    });
    const people = makePeople({
      proposals: [
        p("link", null),
        p("for-sean", SEAN),
        p("for-kim", KIM),
        p("old", null, 10),
        p("other", null, 5000, "t2"),
        // issue 1268: a link made while Sean was already in the team, and one
        // that does not record who was: never offered for Sean.
        p("before-sean", null, 5000, TEAM, [KIM, SEAN]),
        p("unrecorded", null, 5000, TEAM, null),
      ],
    });
    const status = makeTeamsStatus();
    expect(proposalsFor(SEAN, status, people, now).map((x) => x.invite_id)).toEqual(["for-sean", "link"]);
    const granted = makePeople({
      ...people,
      grants: [
        {
          relay_origin: "o",
          account_id: SEAN,
          account_fingerprint: SEAN_FP,
          display_name: "Sean",
          role: "viewer",
          scope: whole,
          created_at: "",
          updated_at: "",
        },
      ],
    });
    expect(proposalsFor(SEAN, status, granted, now)).toEqual([]);
  });

  it("finds the people who can see a workspace", () => {
    const session = (scope: RelaySessionSummary["scope"], own = false): RelaySessionSummary => ({
      session_id: "s",
      guest_device_id: "d",
      guest_account_id: SEAN,
      device_name: "Sean's Mac",
      device_fingerprint: "f",
      account_fingerprint: SEAN_FP,
      role: "viewer",
      scope,
      own_account: own,
      attached: true,
      transport: "pipe",
      started_at_ms: 1,
    });
    const people = makePeople({
      connected: [
        session({ kind: "machine" }),
        session({ kind: "granted", workspaces: ["w1"], repositories: [] }),
        session({ kind: "granted", workspaces: [], repositories: ["r1"] }),
        session({ kind: "granted", workspaces: ["w2"], repositories: [] }),
        session({ kind: "nothing" }),
        session({ kind: "machine" }, true),
      ],
    });
    expect(connectedToWorkspace(people, "w1", "r1")).toHaveLength(3);
    expect(connectedToWorkspace(people, "w9", null)).toHaveLength(1);
  });

  it("flags a link refused by a confirmed binding, not a tentative one", () => {
    const preview = (bound: string | null, confirmed: boolean): RelayLinkPreview => ({
      invite_id: "i",
      team_id: TEAM,
      inviter_account_id: SEAN,
      link_fingerprint: SEAN_FP,
      for_this_relay: true,
      bound_fingerprint: bound,
      bound_confirmed: confirmed,
      pinned_fingerprint: null,
    });
    expect(bindingConflict(preview(null, false))).toBe(false);
    expect(bindingConflict(preview(NEW_FP, false))).toBe(false);
    expect(bindingConflict(preview(SEAN_FP, true))).toBe(false);
    expect(bindingConflict(preview(NEW_FP, true))).toBe(true);
  });
});
