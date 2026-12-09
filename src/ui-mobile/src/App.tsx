import { useReducer } from "react";
import { useTranslation } from "react-i18next";
import { NavBar, PillButton, TabBar, type TabBarItem } from "./design";
import { FEATURE, FACTORIES_FEATURE, USAGE_FEATURE, useInbox } from "./client";
import { disconnect } from "./services/rpc";
import type { ActiveConnection } from "./types";
import { ChatScreen } from "./screens/ChatScreen";
import { InboxScreen } from "./screens/InboxScreen";
import { PairScreen } from "./screens/PairScreen";
import { PlanScreen } from "./screens/PlanScreen";
import { RelayScreen } from "./screens/RelayScreen";
import { FeatureTab } from "./shell/FeatureTab";
import { navigate, type Route, type Tab } from "./shell/nav";
import { Screen } from "./shell/Screen";

// Relayed sessions are opened per visit (their ids start with `relay:`), so
// leaving one closes it; direct pairings keep their connection.
const isRelayed = (c: ActiveConnection) => c.id.startsWith("relay:");

const START: Route = { kind: "pair" };

// Dev builds only (`?route=` with the mock host): start past the Pair screen.
function startRoute(initial: string | null | undefined): Route {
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
      return START;
  }
}

export function App({ initial }: { initial?: string | null } = {}) {
  const [route, dispatch] = useReducer(navigate, initial, startRoute);

  switch (route.kind) {
    case "pair":
      return (
        <PairScreen
          onOpen={(machine) => dispatch({ type: "open", machine })}
          onOpenRelay={(enrolLink) => dispatch({ type: "relay", enrolLink })}
        />
      );
    case "relay":
      return (
        <RelayScreen
          initialLink={route.enrolLink}
          onConnected={(machine) => dispatch({ type: "open", machine })}
          onBack={() => dispatch({ type: "pair" })}
        />
      );
    case "main":
      return (
        <Main
          route={route}
          dispatch={dispatch}
          onSwitchMachine={() => {
            if (isRelayed(route.machine)) void disconnect(route.machine.id).catch(() => undefined);
            dispatch({ type: "pair" });
          }}
        />
      );
  }
}

interface MainProps {
  route: Extract<Route, { kind: "main" }>;
  dispatch: (action: Parameters<typeof navigate>[1]) => void;
  onSwitchMachine: () => void;
}

function Main({ route, dispatch, onSwitchMachine }: MainProps) {
  const { t } = useTranslation("shell");
  const { machine, tab, stack } = route;
  const needsYou = useInbox(machine.id).needsYou.length;
  const top = stack[stack.length - 1];

  if (top?.kind === "chat") {
    return (
      <ChatScreen
        key={`${top.chatSessionId}`}
        machine={machine}
        chatSessionId={top.chatSessionId}
        workspaceId={top.workspaceId}
        title={top.title}
        onBack={() => dispatch({ type: "pop" })}
        onReviewPlan={(toolUseId) =>
          dispatch({
            type: "push",
            screen: { kind: "plan", chatSessionId: top.chatSessionId, workspaceId: top.workspaceId, toolUseId, title: top.title },
          })
        }
        onPairAgain={onSwitchMachine}
      />
    );
  }
  if (top?.kind === "plan") {
    return (
      <PlanScreen
        machine={machine}
        chatSessionId={top.chatSessionId}
        toolUseId={top.toolUseId}
        title={top.title}
        onBack={() => dispatch({ type: "pop" })}
        onPairAgain={onSwitchMachine}
      />
    );
  }

  const items: TabBarItem<Tab>[] = [
    { id: "inbox", label: t("tab_inbox"), icon: "notify", badge: needsYou },
    { id: "workspaces", label: t("tab_workspaces"), icon: "folder" },
    { id: "factories", label: t("tab_factories"), icon: "workflow" },
    { id: "usage", label: t("tab_usage"), icon: "usage" },
  ];

  return (
    <Screen
      header={
        <NavBar
          title={items.find((i) => i.id === tab)?.label ?? ""}
          trailing={
            <PillButton
              label={machine.name}
              variant="ghost"
              icon="chevron-left"
              onPress={onSwitchMachine}
            />
          }
        />
      }
      footer={<TabBar label={t("tabs_label")} items={items} value={tab} onChange={(id) => dispatch({ type: "tab", tab: id })} />}
    >
      {tab === "inbox" ? (
        <InboxScreen
          machine={machine}
          onPairAgain={onSwitchMachine}
          onOpenChat={(chat) => dispatch({ type: "push", screen: { kind: "chat", ...chat } })}
          onReviewPlan={(plan) => dispatch({ type: "push", screen: { kind: "plan", ...plan } })}
        />
      ) : null}
      {tab === "workspaces" ? (
        <FeatureTab connectionId={machine.id} machine={machine.name} feature={FEATURE.chat} name={t("tab_workspaces")} />
      ) : null}
      {tab === "factories" ? (
        <FeatureTab connectionId={machine.id} machine={machine.name} feature={FACTORIES_FEATURE} name={t("tab_factories")} />
      ) : null}
      {tab === "usage" ? (
        <FeatureTab connectionId={machine.id} machine={machine.name} feature={USAGE_FEATURE.usage} name={t("tab_usage")} />
      ) : null}
    </Screen>
  );
}
