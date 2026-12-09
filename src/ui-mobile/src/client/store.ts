import { useSyncExternalStore } from "react";

// A minimal observable value. ui-mobile has no Zustand; this is all the
// client's stores need, and `useStore` reads one from React with
// `useSyncExternalStore`. State values are replaced, never mutated, so a
// selector that returns a slice of the state gets a stable reference.

export type Listener = () => void;

export interface Store<T> {
  get(): T;
  set(next: T): void;
  update(fn: (prev: T) => T): void;
  subscribe(listener: Listener): () => void;
}

export function createStore<T>(initial: T): Store<T> {
  let value = initial;
  const listeners = new Set<Listener>();
  const set = (next: T) => {
    if (Object.is(next, value)) return;
    value = next;
    for (const l of [...listeners]) l();
  };
  return {
    get: () => value,
    set,
    update: (fn) => set(fn(value)),
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
}

// `select` must return a value already held in the state (or a primitive),
// not a fresh object: React re-renders when the result changes identity.
export function useStore<T, S = T>(
  store: Store<T>,
  select: (state: T) => S = (s) => s as unknown as S,
): S {
  return useSyncExternalStore(
    store.subscribe,
    () => select(store.get()),
    () => select(store.get()),
  );
}
