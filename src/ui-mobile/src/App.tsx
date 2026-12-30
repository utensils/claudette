import { useEffect, useReducer } from "react";
import { useTranslation } from "react-i18next";
import { NavBar, TabBar, type TabBarItem } from "./design";
import { FACTORIES_FEATURE, relayDeviceId, useFeatureGate, useInbox, useMobileClient } from "./client";
import type { ActiveConnection } from "./types";
import { ChatScreen } from "./screens/ChatScreen";
import { InboxScreen } from "./screens/InboxScreen";
import { PairScreen } from "./screens/PairScreen";
import { PlanScreen } from "./screens/PlanScreen";
import { RelayScreen } from "./screens/RelayScreen";
import { ChangesScreen } from "./screens/changes/ChangesScreen";
import { FactoriesScreen } from "./screens/factories/FactoriesScreen";
import { NewTaskScreen } from "./screens/newtask/NewTaskScreen";
import { UsageScreen } from "./screens/usage/UsageScreen";
import { WorkspacesScreen } from "./screens/workspaces/WorkspacesScreen";
import { onRelayWoken } from "./services/push";
import { MachinePill } from "./shell/MachinePill";
import { navigate, type Route, type Tab } from "./shell/nav";
import { Screen } from "./shell/Screen";

// Relayed sessions are opened per visit, so leaving one closes it; direct
// pairings keep their connection.
const isRelayed = (c: ActiveConnection) => relayDeviceId(c.id) !== null;

const START: Route = { kind: "pair" };

/** `initial` lets a dev build start past the Pair screen; production never passes it. */
export function App({ initial = START }: { initial?: Route } = {}) {
  const [route, dispatch] = useReducer(navigate, initial);
  const client = useMobileClient();

  // A push wake reopened a machine (#1132): the start screens show it.
  useEffect(() => {
    const unlisten = onRelayWoken(client, (machine) => dispatch({ type: "woken", machine }));
    return () => {
      void unlisten.then((stop) => stop());
    };
  }, [client]);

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
            dispatch({ type: "pair" });
            if (!isRelayed(route.machine)) return;
            void client.command("disconnect", { id: route.machine.id }).catch(() => undefined);
            client.remove(route.machine.id);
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
  // The Factories tab exists only on a host that advertises `factories` (a desktop; not the headless server or an older one).
  const factoriesGate = useFeatureGate(machine.id, FACTORIES_FEATURE);
  const hasFactories = factoriesGate === "supported";
  // The host stopped advertising it while the tab was open: leave for the Inbox, so the tab coming back later does not pull the user into it.
  useEffect(() => {
    if (route.tab === "factories" && factoriesGate === "unsupported") dispatch({ type: "tab", tab: "inbox" });
  }, [route.tab, factoriesGate, dispatch]);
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

  if (top?.kind === "changes") {
    return (
      <ChangesScreen
        key={top.workspaceId}
        machine={machine}
        target={top}
        onBack={() => dispatch({ type: "pop" })}
        onPairAgain={onSwitchMachine}
        onOpenChat={(chat) => dispatch({ type: "push", screen: { kind: "chat", ...chat } })}
      />
    );
  }

  if (top?.kind === "newtask") {
    return (
      <NewTaskScreen
        machine={machine}
        onCancel={() => dispatch({ type: "pop" })}
        onPairAgain={onSwitchMachine}
        onStarted={(chat) => {
          // The task replaces this screen: Back from its chat returns to Workspaces.
          dispatch({ type: "pop" });
          dispatch({ type: "push", screen: { kind: "chat", ...chat } });
        }}
      />
    );
  }

  const items: TabBarItem<Tab>[] = [
    { id: "inbox", label: t("tab_inbox"), icon: "notify", badge: needsYou },
    { id: "workspaces", label: t("tab_workspaces"), icon: "folder" },
    ...(hasFactories ? [{ id: "factories" as const, label: t("tab_factories"), icon: "workflow" as const }] : []),
    { id: "usage", label: t("tab_usage"), icon: "usage" },
  ];

  // While the host's features are not known yet, a route that starts on Factories shows the Inbox.
  const shown: Tab = tab === "factories" && !hasFactories ? "inbox" : tab;

  return (
    <Screen
      header={
        <NavBar
          title={items.find((i) => i.id === shown)?.label ?? ""}
          trailing={
            <MachinePill machine={machine} onPress={onSwitchMachine} />
          }
        />
      }
      footer={<TabBar label={t("tabs_label")} items={items} value={shown} onChange={(id) => dispatch({ type: "tab", tab: id })} />}
    >
      {shown === "inbox" ? (
        <InboxScreen
          machine={machine}
          onPairAgain={onSwitchMachine}
          onOpenChat={(chat) => dispatch({ type: "push", screen: { kind: "chat", ...chat } })}
          onReviewPlan={(plan) => dispatch({ type: "push", screen: { kind: "plan", ...plan } })}
        />
      ) : null}
      {shown === "workspaces" ? (
        <WorkspacesScreen
          machine={machine}
          onPairAgain={onSwitchMachine}
          onOpenChat={(chat) => dispatch({ type: "push", screen: { kind: "chat", ...chat } })}
          onOpenChanges={(target) => dispatch({ type: "push", screen: { kind: "changes", ...target } })}
          onNewTask={() => dispatch({ type: "push", screen: { kind: "newtask" } })}
        />
      ) : null}
      {shown === "factories" ? (
        <FactoriesScreen machine={machine} onPairAgain={onSwitchMachine} />
      ) : null}
      {shown === "usage" ? (
        <UsageScreen machine={machine} onPairAgain={onSwitchMachine} />
      ) : null}
    </Screen>
  );
}
