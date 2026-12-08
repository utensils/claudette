import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { listFactoryProposals } from "../../services/tauri";
import { useAppStore } from "../../stores/useAppStore";
import type { FactoryProposal } from "../../types/factory";

/**
 * Keep a chat's factory proposals in the store: read them when the chat
 * opens (so cards survive a reload) and follow `factory-proposal-created`
 * and `factory-proposal-updated` (a dismissal or an accepted setup).
 */
export function useFactoryProposals(sessionId: string): void {
  useEffect(() => {
    let active = true;
    listFactoryProposals(sessionId)
      .then((list) => {
        if (active) useAppStore.getState().setFactoryProposals(sessionId, list);
      })
      .catch((e) => console.error("Failed to load factory proposals:", e));
    return () => {
      active = false;
    };
  }, [sessionId]);

  useEffect(() => {
    let active = true;
    const onEvent = (event: { payload: FactoryProposal }) => {
      if (active) useAppStore.getState().upsertFactoryProposal(event.payload);
    };
    const created = listen<FactoryProposal>("factory-proposal-created", onEvent);
    const updated = listen<FactoryProposal>("factory-proposal-updated", onEvent);
    return () => {
      active = false;
      void created.then((fn) => fn());
      void updated.then((fn) => fn());
    };
  }, []);
}
