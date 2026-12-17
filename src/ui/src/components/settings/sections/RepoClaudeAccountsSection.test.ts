import { describe, expect, it } from "vitest";
import { toggleRepositoryAccount } from "./RepoClaudeAccountsSection";

describe("toggleRepositoryAccount", () => {
  it("enables an account once", () => {
    expect(
      toggleRepositoryAccount({ account_ids: ["a1"], default_account_id: null }, "a1", true),
    ).toEqual({ account_ids: ["a1"], default_account_id: null });
    expect(
      toggleRepositoryAccount({ account_ids: ["a1"], default_account_id: null }, "a2", true),
    ).toEqual({ account_ids: ["a1", "a2"], default_account_id: null });
  });

  it("disabling the default account resets the default to the system login", () => {
    expect(
      toggleRepositoryAccount({ account_ids: ["a1", "a2"], default_account_id: "a1" }, "a1", false),
    ).toEqual({ account_ids: ["a2"], default_account_id: null });
    expect(
      toggleRepositoryAccount({ account_ids: ["a1", "a2"], default_account_id: "a1" }, "a2", false),
    ).toEqual({ account_ids: ["a1"], default_account_id: "a1" });
  });
});
