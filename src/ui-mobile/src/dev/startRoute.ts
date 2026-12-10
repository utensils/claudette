import type { Route } from "../shell/nav";

/** Dev builds only (`?route=` with the mock host): start past the Pair screen. */
export function startRoute(initial: string | null): Route | undefined {
  const machine = { id: "saved-1", name: "Studio" };
  switch (initial) {
    case "inbox":
      return { kind: "main", machine, tab: "inbox", stack: [] };
    case "chat":
      return { kind: "main", machine, tab: "inbox", stack: [{ kind: "chat", chatSessionId: "chat-1", workspaceId: "ws-1", title: "Saved payment methods" }] };
    case "plan":
      return { kind: "main", machine, tab: "inbox", stack: [{ kind: "plan", chatSessionId: "chat-2", workspaceId: "ws-1", toolUseId: "tool-p", title: "Order history pagination" }] };
    case "workspaces":
    case "factories":
    case "usage":
      return { kind: "main", machine, tab: initial, stack: [] };
    case "changes":
      return {
        kind: "main",
        machine,
        tab: "workspaces",
        stack: [{ kind: "changes", workspaceId: "ws-3", name: "Webhook signature check", branch: "fix/webhook-sig", worktreePath: "/tmp/ws-3", base: "main", archived: false }],
      };
    case "newtask":
      return { kind: "main", machine, tab: "workspaces", stack: [{ kind: "newtask" }] };
    case "relay":
      return { kind: "relay" };
    default:
      return undefined;
  }
}
