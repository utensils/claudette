// Undo and redo over whole definitions.

/** Changes of one kind this close together are one step back. */
export const MERGE_MS = 800;
const LIMIT = 200;

export interface History<T> {
  past: T[];
  present: T;
  future: T[];
  /** What the last change was of, and when. */
  key: string | null;
  at: number;
}

export const historyOf = <T>(present: T): History<T> => ({ past: [], present, future: [], key: null, at: 0 });

/** `key` names a change that goes on, such as typing in one field. */
export function record<T>(history: History<T>, next: T, key: string | null, now: number): History<T> {
  if (next === history.present) return history;
  const merge = key !== null && key === history.key && now - history.at < MERGE_MS;
  return {
    past: merge ? history.past : [...history.past, history.present].slice(-LIMIT),
    present: next,
    future: [],
    key,
    at: now,
  };
}

export function undo<T>(history: History<T>): History<T> {
  const previous = history.past.at(-1);
  if (previous === undefined) return history;
  return {
    past: history.past.slice(0, -1),
    present: previous,
    future: [history.present, ...history.future],
    key: null,
    at: 0,
  };
}

export function redo<T>(history: History<T>): History<T> {
  const [next, ...future] = history.future;
  if (next === undefined) return history;
  return { past: [...history.past, history.present], present: next, future, key: null, at: 0 };
}
