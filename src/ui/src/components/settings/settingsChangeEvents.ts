// Tiny pub/sub so a settings row can tell the nav (modified counts) and the
// search results that a stored value moved, without a store slice for UI-only
// state. Listeners re-read the stored values.
const EVENT = "claudette:settings-changed";

export function notifySettingsChanged(): void {
  window.dispatchEvent(new Event(EVENT));
}

export function onSettingsChanged(listener: () => void): () => void {
  window.addEventListener(EVENT, listener);
  return () => window.removeEventListener(EVENT, listener);
}
