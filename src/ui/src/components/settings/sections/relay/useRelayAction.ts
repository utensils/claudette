import { useCallback, useState } from "react";
import { toRelayUiError } from "../../../relay/relayModel";
import type { RelayUiError } from "../../../../types/relay";

/**
 * Run relay commands one at a time from a panel: `busy` names the action
 * in flight, `error` holds the last rejection (Rust also records most of
 * them in `status.error`).
 */
export function useRelayAction() {
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<RelayUiError | null>(null);
  const run = useCallback(async (name: string, action: () => Promise<unknown>) => {
    setBusy(name);
    setError(null);
    try {
      await action();
      return true;
    } catch (e) {
      setError(toRelayUiError(e));
      return false;
    } finally {
      setBusy(null);
    }
  }, []);
  const clear = useCallback(() => setError(null), []);
  return { busy, error, run, clear };
}
