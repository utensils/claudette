// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanupUi, renderUi } from "../../ui/test-render";
import { useAppStore } from "../../../stores/useAppStore";
import type { RelayContact } from "../../../types/relay";
import type { RelayReceivedDocument } from "../../../types/relayDocuments";
import { SEAN, makeContact, makeTeamsStatus } from "../../people/peopleFixtures";
import { actUi } from "../../ui/test-render";
import { buttonByText, click, settle, typeInto } from "../../people/testUtils";

const services = vi.hoisted(() => ({
  relayGetReceivedDoc: vi.fn(),
  relayDeleteReceivedDoc: vi.fn(),
  relayListReceivedDocs: vi.fn(),
}));
vi.mock("../../../services/tauri/relayDocuments", () => services);
// The user's own document commands must never be reached from here.
const documents = vi.hoisted(() => ({ guard: vi.fn() }));
vi.mock("../../../services/tauri/documents", () => ({
  openDocumentInBrowser: documents.guard,
  exportDocumentHtml: documents.guard,
  getDocumentVersion: documents.guard,
  listDocumentVersions: documents.guard,
  searchDocuments: documents.guard,
  countDocuments: documents.guard,
  getDocumentFacets: documents.guard,
  getDocumentsAvailability: documents.guard,
}));
const people = vi.hoisted(() => ({ relayCompareFingerprint: vi.fn() }));
vi.mock("../../../services/tauri", () => ({
  relayCompareFingerprint: people.relayCompareFingerprint,
  relayReverifyContact: vi.fn(),
  openUrl: vi.fn(),
}));
vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) => (opts ? `${key}:${JSON.stringify(opts)}` : key),
    i18n: { language: "en" },
  }),
}));

import { ReceivedDocumentView } from "./ReceivedDocumentView";

const RID = "7a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c4d";

function doc(overrides: Partial<RelayReceivedDocument> = {}): RelayReceivedDocument {
  return {
    id: RID,
    title: "Plan",
    description: "",
    tags: [],
    latest_version: 2,
    sender_account_id: SEAN,
    sender_name: "Sean",
    from_own_account: false,
    sender_trust: "first_use",
    relay_origin: "https://relay.example.com",
    conflicting: false,
    expires_at: Date.now() + 1000,
    received_at: "2026-12-10T00:00:00Z",
    updated_at: "2026-12-10T00:00:00Z",
    ...overrides,
  };
}

function version(n: number) {
  return {
    version: n,
    title: "Plan",
    description: "",
    tags: [],
    byte_size: 10,
    hosts: [],
    warnings: [],
    sender_device_id: "d",
    sent_at: 1,
    expires_at: Date.now() + 1000,
    received_at: "2026-12-10T00:00:00Z",
    url: `claudette-doc://received/${RID}/v${n}`,
  };
}

async function show(d: RelayReceivedDocument, contact: RelayContact = makeContact()) {
  useAppStore.setState({
    relayStatus: makeTeamsStatus(contact),
    receivedDocuments: [d],
    openReceivedId: RID,
  });
  services.relayGetReceivedDoc.mockResolvedValue({ document: d, versions: [version(2), version(1)] });
  const view = await renderUi(<ReceivedDocumentView id={RID} />);
  await settle();
  return view.container;
}

// happy-dom would otherwise fetch the received frame's URL over the network.
const happyDom = (window as unknown as { happyDOM?: { settings: { disableIframePageLoading: boolean } } })
  .happyDOM;
if (happyDom) happyDom.settings.disableIframePageLoading = true;

describe("ReceivedDocumentView", () => {
  beforeEach(() => vi.clearAllMocks());
  afterEach(cleanupUi);

  it("renders in the received namespace, without any agent action", async () => {
    const c = await show(doc({ sender_trust: "link" }));
    const frame = c.querySelector("iframe");
    expect(frame?.getAttribute("src")).toMatch(new RegExp(`received/${RID}/v2$`));
    expect(frame?.getAttribute("sandbox")).toBe("allow-scripts allow-popups");
    expect(c.textContent).not.toMatch(/ask|chat/i);
    expect(documents.guard).not.toHaveBeenCalled();
  });

  it("marks a first-use sender unverified and offers People's comparison", async () => {
    const c = await show(doc({ sender_trust: "first_use" }), makeContact({ verified_by: "first_use" }));
    expect(c.querySelector('[data-testid="received-unverified"]')?.textContent).toContain(
      "received.from_unverified",
    );
    expect(
      c.querySelector('[data-testid="received-compare"] input[aria-label="people_compare_label"]'),
    ).not.toBeNull();
  });

  it("shows the core's trust as given, never this device's current trust instead", async () => {
    // The pin says compared now, but the core says the document was signed
    // by a key the sender no longer uses: it stays unverified.
    const c = await show(doc({ sender_trust: "superseded" }), makeContact({ verified_by: "compared" }));
    expect(c.querySelector('[data-testid="received-unverified"]')?.textContent).toContain(
      "received.from_old_key",
    );
    expect(c.textContent).not.toContain("people_verified_compared");
    expect(c.textContent).toContain("received.superseded");
  });

  it("does not upgrade a first-use document from a newer pin until the core says so", async () => {
    const c = await show(doc({ sender_trust: "first_use" }), makeContact({ verified_by: "link" }));
    expect(c.querySelector('[data-testid="received-unverified"]')).not.toBeNull();
  });

  it("shows a verified sender with how they were verified", async () => {
    const c = await show(doc({ sender_trust: "compared" }), makeContact({ verified_by: "compared" }));
    expect(c.querySelector('[data-testid="received-unverified"]')).toBeNull();
    expect(c.textContent).toContain("people_verified_compared");
    expect(c.querySelector('[data-testid="received-compare"]')).toBeNull();
  });

  it("labels refused and unpinned senders, and own documents", async () => {
    let c = await show(doc({ sender_trust: "refused" }));
    expect(c.textContent).toContain("received.from_refused");
    await cleanupUi();
    c = await show(doc({ sender_trust: "unpinned" }));
    expect(c.textContent).toContain("received.from_unverified");
    expect(c.textContent).toContain("received.unpinned_hint");
    await cleanupUi();
    c = await show(doc({ sender_trust: "own", from_own_account: true }));
    expect(c.textContent).toContain("received.from_own");
    expect(c.querySelector('[data-testid="received-compare"]')).toBeNull();
  });

  it("shows People's warning for a pending identity change on a verified sender (D93)", async () => {
    // The core still says `compared` while the contact's key change is pending.
    const c = await show(
      doc({ sender_trust: "compared" }),
      makeContact({
        verified_by: "compared",
        status: { state: "identity_changed", pinned_fingerprint: "a", new_fingerprint: "b" },
      }),
    );
    expect(c.querySelector('[data-testid="received-identity-changed"]')).not.toBeNull();
    expect(c.querySelector('[data-testid="people-key-change"]')).not.toBeNull();
    expect(c.querySelector('[data-testid="received-identity-changed-badge"]')).not.toBeNull();
  });

  /** A read of the received list, as a contacts change or `document-received` triggers. */
  async function reread(next: RelayReceivedDocument) {
    services.relayListReceivedDocs.mockResolvedValue([next]);
    services.relayGetReceivedDoc.mockResolvedValue({ document: next, versions: [version(2), version(1)] });
    await actUi(() => void useAppStore.getState().refreshReceivedDocuments());
    await settle();
  }

  it("moves a Compared label when a refusal or key change lands while the view is open", async () => {
    const c = await show(doc({ sender_trust: "compared" }), makeContact({ verified_by: "compared" }));
    expect(c.textContent).toContain("people_verified_compared");
    await reread(doc({ sender_trust: "refused" }));
    expect(c.textContent).not.toContain("people_verified_compared");
    expect(c.textContent).toContain("received.from_refused");
    await reread(doc({ sender_trust: "superseded" }));
    expect(c.textContent).toContain("received.from_old_key");
  });

  it("updates the label after a fingerprint comparison matches", async () => {
    const c = await show(doc({ sender_trust: "first_use" }), makeContact({ verified_by: "first_use" }));
    expect(c.querySelector('[data-testid="received-unverified"]')).not.toBeNull();
    people.relayCompareFingerprint.mockResolvedValue(true);
    services.relayListReceivedDocs.mockResolvedValue([doc({ sender_trust: "compared" })]);
    services.relayGetReceivedDoc.mockResolvedValue({
      document: doc({ sender_trust: "compared" }),
      versions: [version(2)],
    });
    await typeInto(c.querySelector<HTMLInputElement>('input[aria-label="people_compare_label"]')!, "12345");
    await click(buttonByText("people_compare"));
    await settle();
    await settle();
    expect(c.querySelector('[data-testid="received-unverified"]')).toBeNull();
    expect(c.textContent).toContain("people_verified_compared");
  });

  it("shows the warning when a conflicting copy of the same version arrives", async () => {
    const c = await show(doc({ sender_trust: "link" }));
    expect(c.textContent).not.toContain("received.conflicting");
    await reread(doc({ sender_trust: "link", conflicting: true }));
    expect(c.textContent).toContain("received.conflicting");
  });

  it("deletes through the received command only", async () => {
    services.relayDeleteReceivedDoc.mockResolvedValue(true);
    services.relayListReceivedDocs.mockResolvedValue([]);
    await show(doc({ sender_trust: "link" }));
    const del = [...document.querySelectorAll("button")].find((b) => b.textContent === "received.delete")!;
    await click(del);
    await click(document.querySelector('[data-testid="received-delete-confirm"]')!);
    await settle();
    expect(services.relayDeleteReceivedDoc).toHaveBeenCalledWith(RID);
    expect(useAppStore.getState().openReceivedId).toBeNull();
    expect(documents.guard).not.toHaveBeenCalled();
  });
});
