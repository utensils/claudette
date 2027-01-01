import { describe, expect, it } from "vitest";
import type { RelayStatus } from "../../../types/relay";
import type { RelayShared } from "../../../types/relayDocuments";
import { KIM, SEAN, TEAM, makeContact, makeTeam, makeTeamsStatus } from "../../people/peopleFixtures";
import { makeDevice } from "../../relay/relayTestFixtures";
import {
  canShareTo,
  defaultExpiry,
  keepExpirySeconds,
  expiryChoices,
  missedReasonKey,
  pageErrorKey,
  pagesOffered,
  personEligibility,
  shareErrorKey,
  shareOutcome,
  shareRecipients,
  sharingOffered,
} from "./shareModel";
import { makeDiscovery } from "./sharingFixtures";

const DAY = 86_400;
const ALEX = "0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d90";

function status(overrides: Partial<RelayStatus> = {}): RelayStatus {
  return makeTeamsStatus(undefined, { relay: makeDiscovery(), ...overrides });
}

describe("feature gating", () => {
  it("offers sharing and pages only when enrolled and the relay advertises them", () => {
    expect(sharingOffered(status())).toBe(true);
    expect(pagesOffered(status())).toBe(true);
    expect(sharingOffered(status({ relay: makeDiscovery({ mailbox: false }) }))).toBe(false);
    expect(pagesOffered(status({ relay: makeDiscovery({ pages: false }) }))).toBe(false);
    expect(pagesOffered(status({ relay: { ...makeDiscovery(), pages_content_origin: null } }))).toBe(
      false,
    );
    expect(sharingOffered(status({ phase: "signed_out" }))).toBe(false);
    expect(pagesOffered(status({ phase: "signed_out" }))).toBe(false);
    expect(sharingOffered(status({ relay: null }))).toBe(false);
    expect(sharingOffered(null)).toBe(false);
  });
});

describe("who can receive a share (D78)", () => {
  it("is ready only for a pinned person confirmed by a link or a comparison", () => {
    expect(personEligibility(makeContact({ verified_by: "link" }))).toBe("ready");
    expect(personEligibility(makeContact({ verified_by: "compared" }))).toBe("ready");
    expect(personEligibility(makeContact({ verified_by: "first_use" }))).toBe("compare_first");
    expect(personEligibility(makeContact({ verified_by: null }))).toBe("compare_first");
    expect(personEligibility(makeContact({ verified_by: null, fingerprint: null }))).toBe(
      "unavailable",
    );
    expect(
      personEligibility(
        makeContact({
          verified_by: "link",
          status: { state: "identity_changed", pinned_fingerprint: "a", new_fingerprint: "b" },
        }),
      ),
    ).toBe("identity_changed");
    expect(
      personEligibility(
        makeContact({ verified_by: "compared", status: { state: "refused", code: "x", message: "y" } }),
      ),
    ).toBe("refused");
    expect(personEligibility(undefined)).toBe("unavailable");
  });

  it("never lets a first-use account be sent to, until it is compared", () => {
    const firstUse = status({
      teams: {
        available: true,
        teams: [makeTeam()],
        unconfirmed: [],
        first_teams: false,
        invites: [],
        contacts: [makeContact({ verified_by: "first_use" })],
        error: null,
      },
    });
    const r = shareRecipients(firstUse);
    expect(r.people.map((p) => [p.accountId, p.eligibility])).toEqual([[SEAN, "compare_first"]]);
    expect(canShareTo({ kind: "person", accountId: SEAN }, r)).toBe(false);
    // A team whose only other member is first use sends to nobody: not offered.
    expect(r.teams[0].needCompare.map((p) => p.accountId)).toEqual([SEAN]);
    expect(r.teams[0].receiving).toEqual([]);
    expect(canShareTo({ kind: "team", teamId: TEAM }, r)).toBe(false);

    // Once compared, the same person and team can be sent to.
    const compared = shareRecipients(
      status({
        teams: { ...firstUse.teams, contacts: [makeContact({ verified_by: "compared" })] },
      }),
    );
    expect(canShareTo({ kind: "person", accountId: SEAN }, compared)).toBe(true);
    expect(canShareTo({ kind: "team", teamId: TEAM }, compared)).toBe(true);
  });

  it("splits a team into who receives, who must compare first and who is left out", () => {
    const team = makeTeam({
      members: [
        { account_id: SEAN, display_name: "Sean", is_self: false, is_owner: true },
        { account_id: ALEX, display_name: "Alex", is_self: false, is_owner: false },
        { account_id: "c3", display_name: "Cy", is_self: false, is_owner: false },
        { account_id: KIM, display_name: "Kim", is_self: true, is_owner: false },
      ],
    });
    const r = shareRecipients(
      status({
        teams: {
          available: true,
          teams: [team],
          unconfirmed: [],
          first_teams: false,
          invites: [],
          contacts: [
            makeContact({ verified_by: "link" }),
            makeContact({ account_id: ALEX, display_name: "Alex", verified_by: "first_use" }),
            makeContact({
              account_id: "c3",
              display_name: "Cy",
              status: { state: "refused", code: "x", message: "y" },
            }),
          ],
          error: null,
        },
      }),
    );
    const t = r.teams[0];
    expect(t.receiving.map((p) => p.displayName)).toEqual(["Sean"]);
    expect(t.needCompare.map((p) => p.displayName)).toEqual(["Alex"]);
    expect(t.excluded.map((p) => p.displayName)).toEqual(["Cy"]);
    expect(canShareTo({ kind: "team", teamId: TEAM }, r)).toBe(true);
    // The first-use person alone is still not offered.
    expect(canShareTo({ kind: "person", accountId: ALEX }, r)).toBe(false);
    // This account is never a recipient person.
    expect(r.people.some((p) => p.accountId === KIM)).toBe(false);
  });

  it("does not offer a team still joining or refused", () => {
    for (const presence of [{ state: "joining" }, { state: "refused", code: "x" }] as const) {
      const r = shareRecipients(
        status({
          teams: {
            available: true,
            teams: [makeTeam({ presence })],
            unconfirmed: [],
            first_teams: false,
            invites: [],
            contacts: [makeContact()],
            error: null,
          },
        }),
      );
      expect(canShareTo({ kind: "team", teamId: TEAM }, r)).toBe(false);
    }
  });

  it("offers own devices only when the account has another desktop", () => {
    const none = shareRecipients(status({ devices: [makeDevice({ kind: "mobile" })] }));
    expect(none.ownDesktops).toEqual([]);
    expect(canShareTo({ kind: "own_devices" }, none)).toBe(false);
    const one = shareRecipients(
      status({ devices: [makeDevice(), makeDevice({ device_id: "self", is_self: true })] }),
    );
    expect(one.ownDesktops.map((d) => d.device_id)).toEqual(["dev-1"]);
    expect(canShareTo({ kind: "own_devices" }, one)).toBe(true);
    expect(canShareTo(null, one)).toBe(false);
  });
});

describe("share outcome", () => {
  const base: RelayShared = {
    send_id: "s1",
    share: "t1",
    version: 2,
    sent_to: [{ account_id: SEAN, device_id: "d", device_name: "Mac", own_account: false }],
    missed: [],
    tags_truncated: false,
    expires_at: 1,
  };

  it("treats a share that reached nobody as a failure", () => {
    expect(shareOutcome(base)).toBe("sent");
    expect(
      shareOutcome({
        ...base,
        missed: [{ account_id: ALEX, device_id: null, device_name: null, reason: "not_verified" }],
      }),
    ).toBe("partial");
    expect(
      shareOutcome({
        ...base,
        send_id: null,
        share: null,
        sent_to: [],
        missed: [{ account_id: ALEX, device_id: null, device_name: null, reason: "no_desktops" }],
      }),
    ).toBe("none");
  });

  it("has a string for every reason and every error code, and a fixed one otherwise", () => {
    for (const r of [
      "not_pinned",
      "not_verified",
      "refused",
      "quarantined",
      "log_unavailable",
      "log_refused",
      "no_desktops",
      "not_reachable",
      "mailbox_full",
      "not_sent",
      "unconfirmed",
    ]) {
      expect(missedReasonKey(r)).toBe(`share.missed_${r}`);
    }
    expect(missedReasonKey("new_reason")).toBe("share.missed_unknown");
    expect(shareErrorKey("feature_disabled")).toBe("share.error_feature_disabled");
    expect(shareErrorKey("whatever")).toBe("share.error_unknown");
    expect(shareErrorKey("share_unconfirmed")).toBe("share.error_share_unconfirmed");
    expect(pageErrorKey("publish_unconfirmed")).toBe("pages.error_unconfirmed");
    expect(pageErrorKey("confirmation_required")).toBe("pages.error_confirmation_required");
    expect(pageErrorKey("whatever")).toBe("pages.error_unknown");
  });
});

describe("expiry", () => {
  it("offers 1, 7 and 30 days up to the relay's limit, 7 by default", () => {
    expect(expiryChoices(30 * DAY)).toEqual([DAY, 7 * DAY, 30 * DAY]);
    expect(defaultExpiry(expiryChoices(30 * DAY))).toBe(7 * DAY);
    expect(expiryChoices(3 * DAY)).toEqual([DAY]);
    expect(defaultExpiry(expiryChoices(3 * DAY))).toBe(DAY);
    expect(expiryChoices(3600)).toEqual([3600]);
    expect(expiryChoices(undefined)).toEqual([DAY, 7 * DAY, 30 * DAY]);
  });

  it("keeps an update's expiry where it is, rounded up and within the relay's maximum", () => {
    const now = 1_000_000;
    expect(keepExpirySeconds(now + 6 * DAY * 1000, now, 30 * DAY)).toBe(6 * DAY);
    expect(keepExpirySeconds(now + 1500, now, 30 * DAY)).toBe(2);
    expect(keepExpirySeconds(now + 40 * DAY * 1000, now, 30 * DAY)).toBe(30 * DAY);
    expect(keepExpirySeconds(now, now, 30 * DAY)).toBeNull();
    expect(keepExpirySeconds(now - 1, now, 30 * DAY)).toBeNull();
  });
});
