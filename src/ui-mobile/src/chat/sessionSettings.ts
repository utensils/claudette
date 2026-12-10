/**
 * What this phone last sent a chat session with: its plan mode and model.
 *
 * The host does not report either (`get_chat_snapshot`'s `session` carries
 * neither; they live in the desktop's UI store), and a message sent without
 * them starts the agent with plan mode off and the default model. So the
 * phone remembers what it chose itself (New task's "Plan first" and model, or
 * the last send from the chat) and sends it again with each message, instead
 * of silently turning plan mode off. A session this phone never sent to has no
 * entry: the chat shows neutral chips for it. In memory only; a restart of the
 * app forgets it.
 */
export interface SessionModel {
  backend_id: string;
  model: string;
  label: string;
}

export interface SessionSettings {
  /** `undefined`: not known. */
  plan?: boolean;
  /** `undefined`: not known; `null`: the host default was chosen. */
  model?: SessionModel | null;
}

const known = new Map<string, SessionSettings>();
const keyOf = (connectionId: string, chatSessionId: string) => `${connectionId}\u0000${chatSessionId}`;

export function rememberSession(connectionId: string, chatSessionId: string, patch: SessionSettings): void {
  const key = keyOf(connectionId, chatSessionId);
  known.set(key, { ...known.get(key), ...patch });
}

export function recallSession(connectionId: string, chatSessionId: string): SessionSettings {
  return known.get(keyOf(connectionId, chatSessionId)) ?? {};
}

/** For tests. */
export function forgetSessions(): void {
  known.clear();
}
