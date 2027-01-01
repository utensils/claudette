import type { TFunction } from "i18next";
import { asRecord } from "../../client/decode";

const MESSAGES = {
  uncommitted_files: "kept_files",
  unsaved_commits: "kept_commits",
  nested_worktree: "kept_nested",
  not_a_worktree: "kept_unlisted",
  leftover: "kept_leftover",
} as const;

/** What the host says it left on disk when it archived `name`, or `null`
 *  (also from an older host, which answers null). To a host that reports only the
 *  path, that always means uncommitted files. */
export function worktreeLeftMessage(t: TFunction<"workspaces">, name: string, reply: unknown): string | null {
  const record = asRecord(reply);
  const path = record?.kept_worktree_path;
  const left = asRecord(record?.worktree_left) ?? { path, why: "uncommitted_files", restorable: true };
  if (typeof left.path !== "string") return null;
  // A newer host may give a reason this app doesn't know.
  const key = MESSAGES[left.why as keyof typeof MESSAGES] ?? "kept_other";
  const next = t(left.restorable === true ? "kept_reopen" : "kept_checkout_first");
  return t(key, { name, path: left.path, detail: typeof left.detail === "string" ? left.detail : "", next });
}
