// Fixtures for relay UI tests, built from the real types.

import type { RelayOwnDevice, RelayStatus } from "../../types/relay";

export function makeDevice(overrides: Partial<RelayOwnDevice> = {}): RelayOwnDevice {
  return {
    device_id: "dev-1",
    name: "Studio Mac",
    kind: "desktop",
    fingerprint: "12345 67890 12345 67890 12345 67890",
    is_self: false,
    online: null,
    ...overrides,
  };
}

export function makeStatus(overrides: Partial<RelayStatus> = {}): RelayStatus {
  return {
    enabled: true,
    url: "https://relay.example.com",
    direct_connections: true,
    local_account: true,
    removal_offer: null,
    phase: "enrolled",
    relay: null,
    device_id: "self",
    device_fingerprint: "11111 22222 33333 44444 55555 66666",
    account: null,
    connection: "connected",
    stop_reason: null,
    ready: true,
    devices: [],
    teams: { available: false, teams: [], unconfirmed: [], first_teams: false, invites: [], contacts: [], error: null },
    sign_in: null,
    enrolment: null,
    requests: [],
    ticket: null,
    error: null,
    log_problem: null,
    ...overrides,
  };
}
