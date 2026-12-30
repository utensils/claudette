// @vitest-environment happy-dom

import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanupUi, renderUi } from "../../ui/test-render";
import { useAppStore } from "../../../stores/useAppStore";
import { makeTeamsStatus } from "../../people/peopleFixtures";
import { makeDiscovery } from "./sharingFixtures";

vi.mock("../../../services/tauri/relayDocuments", () => ({}));
vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({ t: (key: string) => key, i18n: { language: "en" } }),
}));

import { useDocumentSharing } from "./useDocumentSharing";

const DOC = "0b8f5c1e-3a2d-4c6b-9e7f-1a2b3c4d5e6f";

/** The items as a header's More actions menu shows them. */
function SharingItems({ documentId, version }: { documentId: string; version: number }) {
  return <>{useDocumentSharing(documentId, version).menuItems(() => {})}</>;
}

async function labels(features: Parameters<typeof makeDiscovery>[0], phase = "enrolled" as const) {
  useAppStore.setState({
    relayStatus: makeTeamsStatus(undefined, { phase, relay: makeDiscovery(features) }),
  });
  const { container } = await renderUi(<SharingItems documentId={DOC} version={2} />);
  const text = [...container.querySelectorAll("button")].map((b) => b.textContent);
  await cleanupUi();
  return text;
}

describe("useDocumentSharing", () => {
  afterEach(cleanupUi);

  it("shows each entry point only when the relay offers it", async () => {
    expect(await labels({})).toEqual(["share.menu_item", "pages.menu_item"]);
    expect(await labels({ mailbox: false })).toEqual(["pages.menu_item"]);
    expect(await labels({ pages: false })).toEqual(["share.menu_item"]);
    expect(await labels({ mailbox: false, pages: false })).toEqual([]);
  });

  it("shows nothing before this device is enrolled", async () => {
    useAppStore.setState({
      relayStatus: makeTeamsStatus(undefined, { phase: "signed_out", relay: makeDiscovery() }),
    });
    const { container } = await renderUi(<SharingItems documentId={DOC} version={2} />);
    expect(container.querySelectorAll("button")).toHaveLength(0);
  });
});
