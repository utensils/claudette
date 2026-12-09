import { createContext, createElement, useContext, type ReactNode } from "react";
import type { Role } from "./access";
import { getMobileClient, type MobileClient } from "./client";
import type { ConnectionStatus } from "./connection";
import type { InboxState } from "./inbox";
import type { CapabilitiesState, ConnectionSession, FeatureGate } from "./session";
import { useStore } from "./store";

// Hooks for screens. Wrap the app (or a test) in `MobileClientProvider` to
// pick the client; without one, hooks use the app's Tauri client.

const ClientContext = createContext<MobileClient | null>(null);

export function MobileClientProvider(props: { client: MobileClient; children?: ReactNode }) {
  return createElement(ClientContext.Provider, { value: props.client }, props.children);
}

export function useMobileClient(): MobileClient {
  return useContext(ClientContext) ?? getMobileClient();
}

export function useSession(connectionId: string): ConnectionSession {
  return useMobileClient().session(connectionId);
}

/** The connection's state, or `undefined` before the client has heard of it. */
export function useConnectionStatus(connectionId: string): ConnectionStatus | undefined {
  return useStore(useMobileClient().connections.store, (all) => all[connectionId]);
}

export function useCapabilities(connectionId: string): CapabilitiesState {
  return useStore(useSession(connectionId).capabilities);
}

export function useRole(connectionId: string): Role | null {
  const session = useSession(connectionId);
  useStore(session.capabilities);
  useStore(session.role);
  return session.effectiveRole();
}

/**
 * Whether to show something that needs `feature` (and, if given, the right
 * to call `method`). False until the host's capabilities are known.
 */
export function useCan(connectionId: string, feature: string, method?: string): boolean {
  const session = useSession(connectionId);
  // Subscribing re-renders when capabilities or the role change.
  useStore(session.capabilities);
  useStore(session.role);
  return session.can(feature, method);
}

/**
 * Changes each time the link comes up (connect, every reconnect). Put it in
 * the dependencies of the effect that loads a screen's own data, so the
 * screen refetches once per reconnect.
 */
export function useLinkUps(connectionId: string): number {
  return useStore(useSession(connectionId).linkUps);
}

/** Like `useCan`, but `checking` until the host's capabilities are known. */
export function useFeatureGate(connectionId: string, feature: string, method?: string): FeatureGate {
  const session = useSession(connectionId);
  useStore(session.capabilities);
  useStore(session.role);
  return session.gate(feature, method);
}

export function useInbox(connectionId: string): InboxState {
  return useStore(useSession(connectionId).inbox.store);
}
