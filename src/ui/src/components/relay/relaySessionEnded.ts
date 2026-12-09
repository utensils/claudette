// When the host ends a relayed session it sends `relay-session-ended`
// (with the reason) and then the pipe closes, which the remote connection
// layer reports as `remote-connection-lost`. The first already told the
// user why, so the second must not toast again or start reconnecting.

/** How long after `relay-session-ended` a lost connection is expected. */
export const SESSION_ENDED_WINDOW_MS = 10_000;

const ended = new Map<string, number>();

/** The host ended the relayed session `connectionId`. */
export function markRelaySessionEnded(connectionId: string, now = Date.now()): void {
  ended.set(connectionId, now);
}

/** Whether `connectionId`'s session was just ended by its host. Consumes
 *  the mark, so a later drop of a new session is reported again. */
export function takeRelaySessionEnded(connectionId: string, now = Date.now()): boolean {
  const at = ended.get(connectionId);
  ended.delete(connectionId);
  return at !== undefined && now - at <= SESSION_ENDED_WINDOW_MS;
}
