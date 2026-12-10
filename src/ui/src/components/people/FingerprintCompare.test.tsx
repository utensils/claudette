// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanupUi, renderUi } from "../ui/test-render";
import { SEAN, SEAN_FP } from "./peopleFixtures";
import { buttonByText, click, settle, typeInto } from "./testUtils";

const services = vi.hoisted(() => ({ relayCompareFingerprint: vi.fn() }));
vi.mock("../../services/tauri", () => services);
vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({ t: (key: string) => key }),
}));

import { FingerprintCompare } from "./FingerprintCompare";

describe("FingerprintCompare", () => {
  beforeEach(() => vi.clearAllMocks());
  afterEach(cleanupUi);

  it("reports a match or a mismatch from the core", async () => {
    services.relayCompareFingerprint.mockResolvedValueOnce(true).mockResolvedValueOnce(false);
    const { container } = await renderUi(<FingerprintCompare accountId={SEAN} />);
    expect(buttonByText("people_compare").disabled).toBe(true);
    await typeInto(container.querySelector("input")!, SEAN_FP);
    await click(buttonByText("people_compare"));
    await settle();
    expect(services.relayCompareFingerprint).toHaveBeenCalledWith(SEAN, SEAN_FP);
    expect(container.textContent).toContain("people_compare_match");
    await typeInto(container.querySelector("input")!, "1");
    await click(buttonByText("people_compare"));
    await settle();
    expect(container.textContent).toContain("people_compare_mismatch");
  });
});
