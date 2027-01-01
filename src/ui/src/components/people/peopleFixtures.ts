// Fixtures for the People tests, built from the real types.

import type {
  RelayContact,
  RelayPeople,
  RelayStatus,
  RelayTeam,
} from "../../types/relay";
import { makeStatus } from "../relay/relayTestFixtures";

export const SEAN = "0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e";
export const KIM = "0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8f";
export const SEAN_FP = "89199 56398 91244 68173 97641 38496";
export const NEW_FP = "28663 26859 97777 68483 63170 73502";
export const TEAM = "3143fce2-1ef4-44be-a9d7-a5968a73209a";

export function makeContact(overrides: Partial<RelayContact> = {}): RelayContact {
  return {
    account_id: SEAN,
    display_name: "Sean",
    fingerprint: SEAN_FP,
    status: { state: "pinned" },
    proposed_role: null,
    verified_by: "link",
    ...overrides,
  };
}

export function makeTeam(overrides: Partial<RelayTeam> = {}): RelayTeam {
  return {
    team_id: TEAM,
    name: "Platform",
    owner_account_id: SEAN,
    is_owner: false,
    members: [
      { account_id: SEAN, display_name: "Sean", is_self: false, is_owner: true },
      { account_id: KIM, display_name: "Kim", is_self: true, is_owner: false },
    ],
    devices: [
      {
        account_id: SEAN,
        device_id: "sean-mac",
        name: "Sean's Mac",
        kind: "desktop",
        fingerprint: "11111 22222 33333 44444 55555 66666",
        own_account: false,
        is_self: false,
        online: { device_id: "sean-mac", connectable: true, app_version: null, online_at: 1 },
      },
    ],
    presence: { state: "joined" },
    ...overrides,
  };
}

export function makeTeamsStatus(
  contact: RelayContact = makeContact(),
  overrides: Partial<RelayStatus> = {},
): RelayStatus {
  return makeStatus({
    account: { account_id: KIM, display_name: "Kim", fingerprint: "12121 21212 12121 21212 12121 21212" },
    teams: {
      available: true,
      teams: [makeTeam()],
      unconfirmed: [],
      first_teams: false,
      invites: [],
      contacts: [contact],
      error: null,
    },
    ...overrides,
  });
}

export function makePeople(overrides: Partial<RelayPeople> = {}): RelayPeople {
  return {
    grants: [],
    connected: [],
    join_requests: [],
    ask_before_join: false,
    proposals: [],
    ...overrides,
  };
}
