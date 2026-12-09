import { useState } from "react";
import { ChatListScreen } from "./screens/ChatListScreen";
import { ChatScreen } from "./screens/ChatScreen";
import { ConnectScreen } from "./screens/ConnectScreen";
import { RelayScreen } from "./screens/RelayScreen";
import { WorkspacesScreen } from "./screens/WorkspacesScreen";
import { disconnect } from "./services/rpc";
import type { ActiveConnection, ChatSession, Workspace } from "./types";

type View =
  | { kind: "connect" }
  | { kind: "relay"; enrolLink?: string }
  | { kind: "workspaces"; connection: ActiveConnection }
  | {
      kind: "chat-list";
      connection: ActiveConnection;
      workspace: Workspace;
    }
  | {
      kind: "chat";
      connection: ActiveConnection;
      workspace: Workspace;
      session: ChatSession;
    };

// Relayed sessions are opened per visit (their ids start with `relay:`), so
// leaving one closes it; direct pairings keep their existing behaviour.
const isRelayed = (c: ActiveConnection) => c.id.startsWith("relay:");

// Top-level navigation: connect (or relay) → workspaces → chat list → chat. The
// chat view (streaming, composer, AskUserQuestion sheet, plan approval
// card) routes through `ChatScreen` below.

export function App() {
  const [view, setView] = useState<View>({ kind: "connect" });

  switch (view.kind) {
    case "connect":
      return (
        <ConnectScreen
          onConnected={(connection) =>
            setView({ kind: "workspaces", connection })
          }
          onOpenRelay={(enrolLink) => setView({ kind: "relay", enrolLink })}
        />
      );
    case "relay":
      return (
        <RelayScreen
          initialLink={view.enrolLink}
          onConnected={(connection) =>
            setView({ kind: "workspaces", connection })
          }
          onBack={() => setView({ kind: "connect" })}
        />
      );
    case "workspaces":
      return (
        <WorkspacesScreen
          connection={view.connection}
          onOpenWorkspace={(workspace) =>
            setView({
              kind: "chat-list",
              connection: view.connection,
              workspace,
            })
          }
          onDisconnect={() => {
            if (isRelayed(view.connection)) {
              void disconnect(view.connection.id).catch(() => undefined);
              setView({ kind: "relay" });
            } else {
              setView({ kind: "connect" });
            }
          }}
        />
      );
    case "chat-list":
      return (
        <ChatListScreen
          connection={view.connection}
          workspace={view.workspace}
          onOpenSession={(session) =>
            setView({
              kind: "chat",
              connection: view.connection,
              workspace: view.workspace,
              session,
            })
          }
          onBack={() =>
            setView({ kind: "workspaces", connection: view.connection })
          }
        />
      );
    case "chat":
      return (
        <ChatScreen
          connection={view.connection}
          workspace={view.workspace}
          session={view.session}
          onBack={() =>
            setView({
              kind: "chat-list",
              connection: view.connection,
              workspace: view.workspace,
            })
          }
        />
      );
  }
}
