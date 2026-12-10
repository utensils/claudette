// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanupUi, renderUi } from "../../ui/test-render";
import { useAppStore } from "../../../stores/useAppStore";
import type { RelayContact } from "../../../types/relay";
import type { RelayReceivedDocument } from "../../../types/relayDocuments";
import { SEAN, makeContact, makeTeamsStatus } from "../../people/peopleFixtures";
import { click, settle } from "../../people/testUtils";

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
vi.mock("../../../services/tauri", () => ({
  relayCompareFingerprint: vi.fn(),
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
    expect(c.querySelector('[data-testid="received-compare"] input[aria-label="people_compare_label"]')).not.toBeNull();
  });

  it("marks a sender unverified when the core records no trust level", async () => {
    const c = await show(doc(), makeContact({ verified_by: null }));
    expect(c.querySelector('[data-testid="received-unverified"]')).not.toBeNull();
  });

  it("shows a verified sender with how they were verified", async () => {
    const c = await show(doc({ sender_trust: "compared" }), makeContact({ verified_by: "compared" }));
    expect(c.querySelector('[data-testid="received-unverified"]')).toBeNull();
    expect(c.textContent).toContain("people_verified_compared");
    expect(c.querySelector('[data-testid="received-compare"]')).toBeNull();
  });

  it("warns when the sender's identity changed", async () => {
    const c = await show(
      doc({ sender_trust: "link" }),
      makeContact({
        verified_by: "link",
        status: { state: "identity_changed", pinned_fingerprint: "a", new_fingerprint: "b" },
      }),
    );
    expect(c.querySelector('[data-testid="received-identity-changed"]')).not.toBeNull();
    expect(c.querySelector('[data-testid="people-key-change"]')).not.toBeNull();
    expect(c.querySelector('[data-testid="received-unverified"]')).not.toBeNull();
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
