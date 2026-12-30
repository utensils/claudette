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

  it("shows both fingerprints for a confirmed binding and forgets it only for a typed fingerprint", async () => {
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

    expect(buttonByText("people_forget_link_fp").disabled).toBe(true);
    const input = document.querySelector<HTMLInputElement>('[data-testid="people-forget-fingerprint"]');
    expect(input?.getAttribute("aria-label")).toBe("people_forget_type_label");
    await typeInto(input!, ` ${NEW_FP} `);
    await click(buttonByText("people_forget_link_fp"));
    await settle();
    expect(services.relayForgetBinding).toHaveBeenCalledWith(SEAN, NEW_FP);
    expect(services.relayInspectLink).toHaveBeenCalledTimes(2);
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
    expect(document.querySelector('[data-testid="people-forget-fingerprint"]')).toBeTruthy();
  });

  it("says the link is still refused when a forget leaves the binding in place", async () => {
    services.relayInspectLink.mockResolvedValue(
      preview({ link_fingerprint: NEW_FP, bound_fingerprint: SEAN_FP, bound_confirmed: true }),
    );
    services.relayForgetBinding.mockResolvedValue(true);
    await openAndCheck();
    expect(document.querySelector('[data-testid="people-forget-still-bound"]')).toBeNull();
    await typeInto(document.querySelector<HTMLInputElement>('[data-testid="people-forget-fingerprint"]')!, SEAN_FP);
    await click(buttonByText("people_forget_link_fp"));
    await settle();
    expect(services.relayInspectLink).toHaveBeenCalledTimes(2);
    expect(document.querySelector('[data-testid="people-forget-still-bound"]')?.textContent).toBe(
      "people_forget_still_bound",
    );
    expect(buttonByText("people_join").disabled).toBe(true);
  });

  it("keeps the binding and says why when the typed fingerprint is the link's", async () => {
    services.relayInspectLink.mockResolvedValue(
      preview({ link_fingerprint: NEW_FP, bound_fingerprint: SEAN_FP, bound_confirmed: true }),
    );
    services.relayForgetBinding.mockRejectedValue({ code: "served_key_differs", message: "differs" });
    await openAndCheck();
    await typeInto(document.querySelector<HTMLInputElement>('[data-testid="people-forget-fingerprint"]')!, SEAN_FP);
    await click(buttonByText("people_forget_link_fp"));
    await settle();
    expect(services.relayForgetBinding).toHaveBeenCalledWith(SEAN, SEAN_FP);
    expect(document.querySelector('[data-testid="people-forget-error"]')?.textContent).toBe("relay_error_served_key_differs");
    expect(document.querySelector('[data-testid="people-bound-fingerprint"]')?.textContent).toBe(SEAN_FP);
    expect(services.relayInspectLink).toHaveBeenCalledTimes(1);
  });
});
