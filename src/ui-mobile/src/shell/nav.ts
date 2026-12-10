import type { ActiveConnection } from "../types";

export type Tab = "inbox" | "workspaces" | "factories" | "usage";

/** A screen pushed over the tabs. */
export type Pushed =
  | { kind: "chat"; chatSessionId: string; workspaceId: string; title: string | null }
  | { kind: "plan"; chatSessionId: string; workspaceId: string; toolUseId: string; title: string | null }
  | { kind: "changes"; workspaceId: string; name: string; branch: string; worktreePath: string | null; base: string | null; archived: boolean }
  | { kind: "newtask" };

export type Route =
  | { kind: "pair" }
  | { kind: "relay"; enrolLink?: string }
  | { kind: "main"; machine: ActiveConnection; tab: Tab; stack: Pushed[] };

export type NavAction =
  | { type: "pair" }
  | { type: "relay"; enrolLink?: string }
  | { type: "open"; machine: ActiveConnection }
  | { type: "tab"; tab: Tab }
  | { type: "push"; screen: Pushed }
  | { type: "pop" };

/** The navigation state machine. Pure, so a test can walk it. */
export function navigate(route: Route, action: NavAction): Route {
  switch (action.type) {
    case "pair":
      return { kind: "pair" };
    case "relay":
      return { kind: "relay", enrolLink: action.enrolLink };
    case "open":
      return { kind: "main", machine: action.machine, tab: "inbox", stack: [] };
    case "tab":
      // Choosing a tab leaves whatever was pushed over the old one.
      return route.kind === "main" ? { ...route, tab: action.tab, stack: [] } : route;
    case "push":
      return route.kind === "main" ? { ...route, stack: [...route.stack, action.screen] } : route;
    case "pop":
      return route.kind === "main" ? { ...route, stack: route.stack.slice(0, -1) } : route;
  }
}
