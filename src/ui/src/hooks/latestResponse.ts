/**
 * Orders overlapping fetches of one list. Call it when a request starts; the
 * function it returns says, when the response lands, whether no newer request
 * for the same key has already been applied.
 *
 * Module-wide rather than per hook instance, so a request left over from an
 * unmounted page can't overwrite what its successor fetched.
 */
const issued = new Map<string, number>();
const applied = new Map<string, number>();

export function startRequest(key: string): () => boolean {
  const seq = (issued.get(key) ?? 0) + 1;
  issued.set(key, seq);
  return () => {
    if (seq < (applied.get(key) ?? 0)) return false;
    applied.set(key, seq);
    return true;
  };
}
