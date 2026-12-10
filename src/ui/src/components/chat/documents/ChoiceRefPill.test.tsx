// @vitest-environment happy-dom

// A choice pill from a document names the document and the version that
// was shown, in its text, tooltip and remove button.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "../../../i18n";
import { cleanupUi, renderUi } from "../../ui/test-render";
import { ChoiceRefPill } from "./DocRefPill";
import { makeChoiceRef } from "./composerRefs";
import { resetDocumentLookups } from "./useDocumentRecord";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => {})) }));

const DOC = "3f1c2a4e-9b7d-4c1a-8e2f-0a1b2c3d4e5f";

const pick = (documentId: string | null, version: number | null) =>
  makeChoiceRef({
    optionId: "B",
    optionName: "Catch up once",
    caption: "Missed runs",
    documentId,
    version,
  })!;

async function settle() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("ChoiceRefPill", () => {
  beforeEach(() => {
    resetDocumentLookups();
    invoke.mockReset();
  });
  afterEach(async () => {
    await cleanupUi();
    await i18n.changeLanguage("en");
  });

  it("names the document and the version that was shown", async () => {
    invoke.mockResolvedValue({ id: DOC, title: "Missed scheduled runs", current_version: 4 });
    const { container } = await renderUi(
      <ChoiceRefPill choice={pick(DOC, 2)} onOpen={() => {}} onRemove={() => {}} />,
    );
    await settle();
    expect(invoke).toHaveBeenCalledWith("documents_get", { id: DOC });
    const pill = container.querySelector('[data-testid="choice-ref-pill"]') as HTMLElement;
    const open = pill.querySelector("button") as HTMLButtonElement;
    expect(open.textContent).toContain("Missed scheduled runs");
    expect(open.textContent).toContain("v2");
    expect(open.textContent).not.toContain("v4");
    expect(open.getAttribute("aria-label")).toBe(
      "Choose B · Catch up once from “Missed runs” in Missed scheduled runs, version 2",
    );
    expect(pill.title).toContain("Missed scheduled runs");
    expect(pill.title).toContain("version 2");
    const remove = pill.querySelectorAll("button")[1] as HTMLButtonElement;
    expect(remove.getAttribute("aria-label")).toContain("Missed scheduled runs");
  });

  it("falls back to a short word while the title is unknown", async () => {
    invoke.mockResolvedValue(null);
    const { container } = await renderUi(<ChoiceRefPill choice={pick(DOC, 3)} />);
    await settle();
    const pill = container.querySelector('[data-testid="choice-ref-pill"]') as HTMLElement;
    expect(pill.textContent).toContain("document");
    expect(pill.textContent).toContain("v3");
    expect(pill.title).toContain("version 3");
  });

  it("says nothing about a document for a choice made in chat", async () => {
    const { container } = await renderUi(<ChoiceRefPill choice={pick(null, null)} />);
    const pill = container.querySelector('[data-testid="choice-ref-pill"]') as HTMLElement;
    expect(invoke).not.toHaveBeenCalled();
    expect(pill.textContent).not.toMatch(/\bv\d/);
    expect(pill.title).not.toContain("version");
  });

  it("is translated", async () => {
    await i18n.changeLanguage("fr");
    invoke.mockResolvedValue({ id: DOC, title: "Exécutions manquées", current_version: 2 });
    const { container } = await renderUi(<ChoiceRefPill choice={pick(DOC, 2)} />);
    await settle();
    const pill = container.querySelector('[data-testid="choice-ref-pill"]') as HTMLElement;
    expect(pill.title).toContain("Exécutions manquées");
    expect(pill.title).toContain("version 2");
    expect(pill.title).toContain("Choisir");
  });
});
