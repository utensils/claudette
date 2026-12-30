// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../../ui/test-render";
import { useAppStore } from "../../../stores/useAppStore";
import type { RelayOutgoingPage } from "../../../types/relayDocuments";
import { makeTeamsStatus } from "../../people/peopleFixtures";
import { buttonByText, click, settle, typeInto } from "../../people/testUtils";
import { makeDiscovery } from "./sharingFixtures";

const services = vi.hoisted(() => ({
  relayCreatePage: vi.fn(),
  relayUpdatePage: vi.fn(),
  relayRemovePage: vi.fn(),
  relayListPages: vi.fn(),
}));
vi.mock("../../../services/tauri/relayDocuments", () => services);
const clipboard = vi.hoisted(() => ({ writeText: vi.fn(() => Promise.resolve()) }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => clipboard);
vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) => (opts ? `${key}:${JSON.stringify(opts)}` : key),
    i18n: { language: "en" },
  }),
}));

import { PageDialog } from "./PageDialog";

const DOC = "0b8f5c1e-3a2d-4c6b-9e7f-1a2b3c4d5e6f";
// Fake values only (D83): no real link or fragment appears in tests.
const LINK = "https://pages.example.invalid/l/FAKEPAGEID#v=1&k=FAKEKEYFAKEKEY";

function page(overrides: Partial<RelayOutgoingPage> = {}): RelayOutgoingPage {
  return {
    id: "p1",
    mode: "private_link",
    document_id: DOC,
    document_title: "Report",
    document_version: 1,
    revision: 1,
    expires_at: Date.now() + 86_400_000,
    state: "live",
    url: null,
    ...overrides,
  };
}

/** The seconds a page has left, give or take the test's own runtime. */
const keeps = (seconds: number) => expect.closeTo(seconds, -1);

function radio(label: string, within: ParentNode = document): HTMLElement {
  const r = [...within.querySelectorAll<HTMLElement>('[role="radio"]')].find(
    (x) => x.textContent?.trim() === label,
  );
  if (!r) throw new Error(`no radio ${label}`);
  return r;
}

const create = () => document.querySelector<HTMLButtonElement>('[data-testid="page-create"]')!;

async function open() {
  const onClose = vi.fn();
  await renderUi(<PageDialog documentId={DOC} version={3} onClose={onClose} />);
  await settle();
  return onClose;
}

describe("PageDialog", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    useAppStore.setState({ relayStatus: makeTeamsStatus(undefined, { relay: makeDiscovery() }) });
    services.relayListPages.mockResolvedValue({ available: true, synced: true, pages: [] });
  });
  afterEach(cleanupUi);

  it("makes a public page only after the person confirms the operator can read it", async () => {
    await open();
    await click(radio("pages.mode_public"));
    expect(document.querySelector('[data-testid="page-mode-body"]')?.textContent).toBe(
      "pages.public_body",
    );
    const confirm = document.querySelector<HTMLInputElement>('[data-testid="page-public-confirm"]')!;
    expect(confirm.checked).toBe(false);
    expect(create().disabled).toBe(true);
    await click(confirm);
    expect(create().disabled).toBe(false);
    // Switching kind drops the confirmation.
    await click(radio("pages.mode_private"));
    await click(radio("pages.mode_public"));
    expect(
      document.querySelector<HTMLInputElement>('[data-testid="page-public-confirm"]')!.checked,
    ).toBe(false);
    await click(document.querySelector('[data-testid="page-public-confirm"]')!);
    services.relayCreatePage.mockResolvedValue({
      page: page({ mode: "public", url: "https://pages.example.invalid/p/FAKE" }),
      link: "https://pages.example.invalid/p/FAKE",
    });
    await click(create());
    await settle();
    expect(services.relayCreatePage).toHaveBeenCalledWith(DOC, 3, "public", true, 7 * 86_400);
  });

  it("shows a private link once, keeps it out of the store, and asks before closing uncopied", async () => {
    const log = vi.spyOn(console, "log");
    const warn = vi.spyOn(console, "warn");
    const onClose = await open();
    services.relayCreatePage.mockResolvedValue({ page: page(), link: LINK });
    await click(create());
    await settle();
    expect(services.relayCreatePage).toHaveBeenCalledWith(DOC, 3, "private_link", false, 7 * 86_400);
    const shown = document.querySelector<HTMLInputElement>('[data-testid="page-link"]');
    expect(shown?.value).toBe(LINK);
    expect(shown?.readOnly).toBe(true);
    expect(JSON.stringify(useAppStore.getState())).not.toContain("FAKEKEY");
    for (let i = 0; i < localStorage.length; i++) {
      expect(localStorage.getItem(localStorage.key(i)!)).not.toContain("FAKEKEY");
    }
    for (const call of [...log.mock.calls, ...warn.mock.calls]) {
      expect(JSON.stringify(call)).not.toContain("FAKEKEY");
    }

    await actUi(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    });
    expect(onClose).not.toHaveBeenCalled();
    expect(document.querySelector('[data-testid="page-close-warning"]')?.textContent).toContain(
      "pages.close_uncopied",
    );
    await click(buttonByText("pages.keep_open"));
    await click(buttonByText("pages.copy"));
    await settle();
    expect(clipboard.writeText).toHaveBeenCalledWith(LINK);
    await click(buttonByText("pages.done"));
    expect(onClose).toHaveBeenCalled();
  });

  it("stays usable while the list waits behind an upload, and warns before losing a link in flight", async () => {
    services.relayListPages.mockReturnValue(new Promise(() => {}));
    let finish: (v: unknown) => void = () => {};
    services.relayCreatePage.mockReturnValue(new Promise((r) => (finish = r)));
    const onClose = await open();
    // The list is loading; the form is not blocked by it.
    expect(document.querySelector('[data-testid="page-list"]')?.textContent).toContain("loading_label");
    expect(create().disabled).toBe(false);
    await click(create());
    expect(create().textContent).toBe("pages.uploading");
    await actUi(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    });
    expect(onClose).not.toHaveBeenCalled();
    expect(document.querySelector('[data-testid="page-close-warning"]')?.textContent).toContain(
      "pages.close_uploading",
    );
    await click(buttonByText("pages.close_anyway"));
    expect(onClose).toHaveBeenCalled();
    finish({ page: page(), link: LINK });
  });

  it("lists a pending page with Remove, and asks again before updating a public page", async () => {
    services.relayListPages.mockResolvedValue({
      available: true,
      synced: true,
      pages: [
        page({ id: "pend", state: "pending" }),
        page({ id: "pub", mode: "public", url: "https://pages.example.invalid/p/FAKE" }),
        page({ id: "other", document_id: "someone-else" }),
      ],
    });
    await open();
    const rows = [...document.querySelectorAll('[data-testid="page-row"]')];
    expect(rows.map((r) => r.getAttribute("data-state"))).toEqual(["pending", "live"]);
    expect(rows[0].textContent).toContain("pages.state_pending");

    await click(buttonByText(`pages.update:${JSON.stringify({ version: 3 })}`));
    const submit = document.querySelector<HTMLButtonElement>('[data-testid="page-update-submit"]')!;
    expect(submit.disabled).toBe(true);
    await click(document.querySelector('[data-testid="page-update-confirm"]')!);
    services.relayUpdatePage.mockResolvedValue({ page: page({ id: "pub" }), link: null, replaces: null });
    await click(submit);
    await settle();
    expect(services.relayUpdatePage).toHaveBeenCalledWith("pub", 3, null, true, keeps(86_400));
  });

  it("updates a private link in place with the pasted link, or offers to remove the old one", async () => {
    services.relayListPages.mockResolvedValue({ available: true, synced: true, pages: [page()] });
    await open();
    await click(buttonByText(`pages.update:${JSON.stringify({ version: 3 })}`));
    services.relayUpdatePage.mockResolvedValue({ page: page({ id: "p2" }), link: LINK, replaces: "p1" });
    await click(document.querySelector('[data-testid="page-update-submit"]')!);
    await settle();
    expect(services.relayUpdatePage).toHaveBeenCalledWith("p1", 3, null, false, keeps(86_400));
    expect(document.querySelector('[data-testid="page-replaces"]')).not.toBeNull();
    services.relayRemovePage.mockResolvedValue(undefined);
    await click(buttonByText("pages.remove_old"));
    await settle();
    expect(services.relayRemovePage).toHaveBeenCalledWith("p1");

    await cleanupUi();
    await open();
    await click(buttonByText(`pages.update:${JSON.stringify({ version: 3 })}`));
    await typeInto(document.querySelector<HTMLInputElement>('input[aria-label="pages.update_paste_label"]')!, LINK);
    await click(document.querySelector('[data-testid="page-update-submit"]')!);
    await settle();
    expect(services.relayUpdatePage).toHaveBeenLastCalledWith("p1", 3, LINK, false, keeps(86_400));
  });

  it("copying a listed address does not count as copying the private link shown", async () => {
    services.relayListPages.mockResolvedValue({
      available: true,
      synced: true,
      pages: [page({ id: "pub", mode: "public", url: "https://pages.example.invalid/p/FAKE" })],
    });
    const onClose = await open();
    services.relayCreatePage.mockResolvedValue({ page: page({ id: "p2" }), link: LINK });
    await click(create());
    await settle();
    await click(buttonByText("pages.copy_address"));
    await settle();
    expect(clipboard.writeText).toHaveBeenCalledWith("https://pages.example.invalid/p/FAKE");
    // Update is held while the private link is uncopied, so it cannot be replaced.
    const update = buttonByText(`pages.update:${JSON.stringify({ version: 3 })}`);
    expect(update.disabled).toBe(true);
    await click(buttonByText("pages.done"));
    expect(onClose).not.toHaveBeenCalled();
    expect(document.querySelector('[data-testid="page-close-warning"]')?.textContent).toContain(
      "pages.close_uncopied",
    );
  });

  it("an update keeps the page's expiry unless another length is picked", async () => {
    // A 7-day link updated after a day: left untouched, the update sends
    // what is left (about 6 days), neither shortened to 1 day nor extended.
    const sixDays = 6 * 86_400;
    services.relayListPages.mockResolvedValue({
      available: true,
      synced: true,
      pages: [page({ expires_at: Date.now() + sixDays * 1000 })],
    });
    await open();
    await click(buttonByText(`pages.update:${JSON.stringify({ version: 3 })}`));
    // The row's own picker, not the create form's.
    const row = document.querySelector('[data-testid="page-row"]')!;
    expect(row.textContent).toContain("pages.update_expiry_hint");
    expect(radio("pages.expiry_keep", row).getAttribute("aria-checked")).toBe("true");
    services.relayUpdatePage.mockResolvedValue({ page: page(), link: null, replaces: null });
    await click(document.querySelector('[data-testid="page-update-submit"]')!);
    await settle();
    expect(services.relayUpdatePage).toHaveBeenLastCalledWith("p1", 3, null, false, keeps(sixDays));

    // Picking a length sends that length.
    await click(buttonByText(`pages.update:${JSON.stringify({ version: 3 })}`));
    const again = document.querySelector('[data-testid="page-row"]')!;
    await click(radio(`share.expiry_days:${JSON.stringify({ count: 1 })}`, again));
    await click(document.querySelector('[data-testid="page-update-submit"]')!);
    await settle();
    expect(services.relayUpdatePage).toHaveBeenLastCalledWith("p1", 3, null, false, 86_400);
  });

  it("maps errors to fixed strings, never the core's text", async () => {
    services.relayCreatePage.mockRejectedValue({
      code: "publish_unconfirmed",
      message: "the relay did not confirm the page; it may be live, so unpublish it",
    });
    await open();
    await click(create());
    await settle();
    expect(document.querySelector('[role="alert"]')?.textContent).toBe("pages.error_unconfirmed");
    expect(document.body.textContent).not.toMatch(/publish/i);
  });

  it("says pages are off when the relay does not offer them", async () => {
    useAppStore.setState({
      relayStatus: makeTeamsStatus(undefined, { relay: makeDiscovery({ pages: false }) }),
    });
    await open();
    expect(document.body.textContent).toContain("pages.unavailable");
    expect(document.querySelector('[data-testid="page-create"]')).toBeNull();
    expect(services.relayListPages).not.toHaveBeenCalled();
  });
});
