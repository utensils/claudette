// Fixtures for the sharing tests, built from the real types.

import type { RelayDiscovery } from "../../../types/relay";

const DAY = 86_400;

/** A relay that offers the mailbox and pages unless told otherwise. */
export function makeDiscovery(overrides: Partial<RelayDiscovery["features"]> = {}): RelayDiscovery {
  return {
    version: 1,
    relay_versions: [1],
    server_version: null,
    features: {
      pipe: true,
      direct_wss: false,
      iroh: false,
      push: false,
      teams: true,
      oidc: false,
      invite_codes: true,
      pages: true,
      mailbox: true,
      ...overrides,
    },
    limits: { page_max_expiry_seconds: 30 * DAY, mailbox_max_expiry_seconds: 30 * DAY },
    oidc_display_name: null,
    pages_content_origin: "https://pages.example.net",
  };
}
