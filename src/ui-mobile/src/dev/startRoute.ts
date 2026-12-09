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
    case "relay":
      return { kind: "relay" };
    default:
      return undefined;
  }
}
