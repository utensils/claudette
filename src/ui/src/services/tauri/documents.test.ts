import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn(() => Promise.resolve([])));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import { listDocumentDecisions } from "./documents";

beforeEach(() => invoke.mockClear());

describe("listDocumentDecisions", () => {
  it("sends the filter as `filter`, empty by default", async () => {
    await listDocumentDecisions();
    await listDocumentDecisions({ status: "accepted", query: "sqlite", repository_id: "r1" });
    expect(invoke).toHaveBeenNthCalledWith(1, "documents_decisions", { filter: {} });
    expect(invoke).toHaveBeenNthCalledWith(2, "documents_decisions", {
      filter: { status: "accepted", query: "sqlite", repository_id: "r1" },
    });
  });
});
