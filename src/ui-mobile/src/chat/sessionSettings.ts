/**
 * What this phone last sent a chat session with: its plan mode and model.
 *
 * An older host does not report either (a newer one reports them in
 * `get_chat_snapshot`'s `turn_settings`, see `turnSettings.ts`, which wins over
 * this per field), and a message sent without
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
  /** Reported by the host (`chat/turnSettings.ts`): kept and sent even when the host's model list lacks it. */
  reported?: true;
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
