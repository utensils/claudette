import type { MobileClient, Unlisten } from "../client";
import { asRecord, str } from "../client/decode";

// The native side forwards each host event as `{connection_id, payload}`
// (`spawn_event_forwarder` in src-mobile). This listens for one event name on
// one connection and hands the handler the inner payload.

export const AGENT_STREAM_EVENT = "agent-stream";
export const PERMISSION_PROMPT_EVENT = "agent-permission-prompt";
/** A waiting prompt was answered, by any client. */
export const PROMPT_RESOLVED_EVENT = "subagent-control-resolved";

export function listenForConnection(
  client: MobileClient,
  event: string,
  connectionId: string,
  handler: (payload: unknown) => void,
): Promise<Unlisten> {
  return client.listen(event, (raw) => {
    const wrapper = asRecord(raw);
    if (!wrapper || str(wrapper, "connection_id") !== connectionId) return;
    handler(wrapper.payload);
  });
}
