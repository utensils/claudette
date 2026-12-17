import { describe, expect, it } from "vitest";
import type { ClaudeAccount } from "../../services/tauri/claudeAccounts";
import {
  buildClaudeAccountMenuOptions,
  claudeAccountLabel,
  claudeSignInTarget,
} from "./claudeAccountChoice";

const account = (id: string, label: string, sort_order = 0): ClaudeAccount => ({
  id,
  label,
  sort_order,
  created_at: "",
});

const accounts = [account("a1", "Work", 0), account("a2", "Personal", 1), account("a3", "Other", 2)];

describe("buildClaudeAccountMenuOptions", () => {
  it("lists inherit, system login, then only the repository's accounts in order", () => {
    const rows = buildClaudeAccountMenuOptions(
      accounts,
      { account_ids: ["a2", "a1"], default_account_id: "a1" },
      { kind: "inherit" },
    );
    expect(rows.map((r) => r.key)).toEqual([
      "inherit",
      "system_login",
      "account:a1",
      "account:a2",
    ]);
    expect(rows[0].accountId).toBe("a1");
    expect(rows.filter((r) => r.selected).map((r) => r.key)).toEqual(["inherit"]);
  });

  it("selects a pinned account or the system login", () => {
    const repo = { account_ids: ["a1", "a2"], default_account_id: null };
    expect(
      buildClaudeAccountMenuOptions(accounts, repo, { kind: "account", account_id: "a2" })
        .find((r) => r.selected)?.key,
    ).toBe("account:a2");
    expect(
      buildClaudeAccountMenuOptions(accounts, repo, { kind: "system_login" })
        .find((r) => r.selected)?.key,
    ).toBe("system_login");
  });

  it("treats a choice no longer enabled for the repository as inherit", () => {
    const rows = buildClaudeAccountMenuOptions(
      accounts,
      { account_ids: ["a1"], default_account_id: "a1" },
      { kind: "account", account_id: "a3" },
    );
    expect(rows.find((r) => r.selected)?.key).toBe("inherit");
  });
});

describe("claudeAccountLabel", () => {
  it("names the system login, known accounts, and falls back to the id", () => {
    expect(claudeAccountLabel(accounts, null, "System login")).toBe("System login");
    expect(claudeAccountLabel(accounts, "a2", "System login")).toBe("Personal");
    expect(claudeAccountLabel(accounts, "gone", "System login")).toBe("gone");
  });
});

describe("claudeSignInTarget", () => {
  it("waits while the account is loading instead of using the system login", () => {
    expect(claudeSignInTarget({ status: "loading", repo: null, workspace: null })).toEqual({
      kind: "wait",
    });
  });

  it("fails when the account can't be determined", () => {
    expect(
      claudeSignInTarget({ status: "error", repo: null, workspace: null, error: "boom" }),
    ).toEqual({ kind: "error", error: "boom" });
  });

  it("targets the workspace's effective account, or the system login", () => {
    const repo = { account_ids: ["a1"], default_account_id: "a1" };
    expect(
      claudeSignInTarget({
        status: "ready",
        repo,
        workspace: { choice: { kind: "inherit" }, effectiveAccountId: "a1" },
      }),
    ).toEqual({ kind: "ready", accountId: "a1" });
    expect(claudeSignInTarget({ status: "ready", repo: null, workspace: null })).toEqual({
      kind: "ready",
      accountId: null,
    });
  });
});
