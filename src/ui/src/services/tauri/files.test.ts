import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn(() => Promise.resolve({})));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import { codeExcerptErrorCode, readWorkspaceCodeExcerpt } from "./files";

beforeEach(() => invoke.mockClear());

describe("readWorkspaceCodeExcerpt", () => {
  it("sends camelCase args with null for an absent commit and diffFrom", async () => {
    await readWorkspaceCodeExcerpt("ws", "src/a.rs", 3, 9);
    await readWorkspaceCodeExcerpt("ws", "src/a.rs", 1, 2, { commit: "abc1234", diffFrom: "def5678" });
    expect(invoke).toHaveBeenNthCalledWith(1, "read_workspace_code_excerpt", {
      workspaceId: "ws",
      relativePath: "src/a.rs",
      commit: null,
      from: 3,
      to: 9,
      diffFrom: null,
    });
    expect(invoke).toHaveBeenNthCalledWith(2, "read_workspace_code_excerpt", {
      workspaceId: "ws",
      relativePath: "src/a.rs",
      commit: "abc1234",
      from: 1,
      to: 2,
      diffFrom: "def5678",
    });
  });
});

describe("codeExcerptErrorCode", () => {
  it("reads the typed prefix and ignores other errors", () => {
    expect(codeExcerptErrorCode("CODE_EXCERPT_AMBIGUOUS_COMMIT: abc1234 matches 2 commits")).toBe(
      "CODE_EXCERPT_AMBIGUOUS_COMMIT",
    );
    expect(codeExcerptErrorCode(new Error("CODE_EXCERPT_INVALID_PATH: \"../x\" is bad"))).toBe(
      "CODE_EXCERPT_INVALID_PATH",
    );
    expect(codeExcerptErrorCode("Workspace not found")).toBeNull();
    expect(codeExcerptErrorCode(undefined)).toBeNull();
  });
});
