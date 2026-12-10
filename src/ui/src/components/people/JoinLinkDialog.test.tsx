// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanupUi, renderUi } from "../ui/test-render";
import { useAppStore } from "../../stores/useAppStore";
import type { RelayLinkPreview } from "../../types/relay";
import { NEW_FP, SEAN, SEAN_FP, TEAM } from "./peopleFixtures";
import { buttonByText, click, settle, typeInto } from "./testUtils";

const services = vi.hoisted(() => ({
  relayInspectLink: vi.fn(),
  relayRedeemLink: vi.fn(),
  relayForgetBinding: vi.fn(),
}));
vi.mock("../../services/tauri", () => services);
vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) => (opts ? `${key}:${JSON.stringify(opts)}` : key),
  }),
}));

import { JoinLinkDialog } from "./JoinLinkDialog";

const LINK = "https://relay.example/join#v=2&k=SECRETKEY123&fp=x&a=y&t=z";

function preview(overrides: Partial<RelayLinkPreview> = {}): RelayLinkPreview {
  return {
    invite_id: "i1",
    team_id: TEAM,
    inviter_account_id: SEAN,
    link_fingerprint: SEAN_FP,
    for_this_relay: true,
    bound_fingerprint: null,
    bound_confirmed: false,
    pinned_fingerprint: null,
    ...overrides,
  };
}

async function openAndCheck() {
  const onClose = vi.fn();
  await renderUi(<JoinLinkDialog onClose={onClose} />);
  await typeInto(document.querySelector<HTMLInputElement>("#people-join-link")!, LINK);
  await click(buttonByText("people_join_check"));
  await settle();
  return onClose;
}

const joined = {
  team_id: TEAM,
  name: "Platform",
  inviter_account_id: SEAN,
  inviter_display_name: "Sean",
  inviter_fingerprint: SEAN_FP,
  inviter_verified: true,
};

describe("JoinLinkDialog", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
  });
  afterEach(cleanupUi);

  it("shows the link's fingerprint before joining and keeps the link out of the store", async () => {
    services.relayInspectLink.mockResolvedValue(preview());
    services.relayRedeemLink.mockResolvedValue(joined);
    await openAndCheck();
    expect(services.relayInspectLink).toHaveBeenCalledWith(LINK);
    expect(document.querySelector('[data-testid="people-link-preview"]')?.textContent).toContain(SEAN_FP);
    expect(JSON.stringify(useAppStore.getState())).not.toContain("SECRETKEY123");
    expect(JSON.stringify({ ...localStorage })).not.toContain("SECRETKEY123");
    await click(buttonByText("people_join"));
    await settle();
    expect(services.relayRedeemLink).toHaveBeenCalledWith(LINK);
    expect(document.querySelector('[data-testid="people-join-done"]')?.textContent).toContain(SEAN_FP);
  });

  it("refuses a link for another relay", async () => {
    services.relayInspectLink.mockResolvedValue(preview({ for_this_relay: false }));
    await openAndCheck();
    expect(document.body.textContent).toContain("people_join_other_relay");
    expect(buttonByText("people_join").disabled).toBe(true);
  });

  it("shows both fingerprints for a confirmed binding and forgets it only on request", async () => {
    services.relayInspectLink
      .mockResolvedValueOnce(preview({ link_fingerprint: NEW_FP, bound_fingerprint: SEAN_FP, bound_confirmed: true }))
      .mockResolvedValueOnce(preview({ link_fingerprint: NEW_FP }));
    services.relayForgetBinding.mockResolvedValue(true);
    await openAndCheck();
    const p = document.querySelector('[data-testid="people-link-preview"]');
    expect(p?.textContent).toContain(NEW_FP);
    expect(document.querySelector('[data-testid="people-bound-fingerprint"]')?.textContent).toBe(SEAN_FP);
    expect(buttonByText("people_join").disabled).toBe(true);
    expect(services.relayForgetBinding).not.toHaveBeenCalled();

    await click(buttonByText("people_forget_binding"));
    await settle();
    expect(services.relayForgetBinding).toHaveBeenCalledWith(SEAN);
    expect(document.querySelector('[data-testid="people-bound-fingerprint"]')).toBeNull();
    expect(buttonByText("people_join").disabled).toBe(false);
  });

  it("points a fingerprint_bound refusal at forgetting the binding", async () => {
    services.relayInspectLink
      .mockResolvedValueOnce(preview())
      .mockResolvedValueOnce(preview({ link_fingerprint: NEW_FP, bound_fingerprint: SEAN_FP, bound_confirmed: true }));
    services.relayRedeemLink.mockRejectedValue({ code: "fingerprint_bound", message: "bound" });
    await openAndCheck();
    await click(buttonByText("people_join"));
    await settle();
    expect(document.body.textContent).toContain("relay_error_fingerprint_bound");
    expect(document.querySelector('[data-testid="people-bound-fingerprint"]')?.textContent).toBe(SEAN_FP);
    expect(buttonByText("people_forget_binding")).toBeTruthy();
  });
});
