export type SendOutcome = "ok" | "host_error" | "lost_reply";

/**
 * A `send_chat_message` handler that models the desktop: it saves the user message under the client's
 * `message_id` first, then fails or not. A repeated id is refused on the key, whatever happened the first
 * time. `lost_reply` is an attempt that reached the host (so the row is saved) but whose answer never came back.
 */
export function storingHost(script: SendOutcome[]) {
  const stored = new Set<string>();
  const handler = (p: Record<string, unknown>) => {
    const id = String(p.message_id);
    if (stored.has(id)) throw "UNIQUE constraint failed: chat_messages.id";
    stored.add(id);
    const step = script.shift() ?? "ok";
    if (step === "host_error") throw "The agent could not start";
    if (step === "lost_reply") throw { kind: "offline", connection_id: "saved-1", message: "The connection dropped" };
    return null;
  };
  return { handler, stored };
}
