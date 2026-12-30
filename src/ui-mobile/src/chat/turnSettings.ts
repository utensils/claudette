/**
 * A chat session's plan mode and model: what the host reports (the optional
 * `turn_settings` object of `get_chat_snapshot`, `claudette::chat_turn_settings`
 * on the host), and which values a message from the phone carries.
 *
 * A message sent without `plan_mode` / `model` runs with plan mode off on the
 * default model, so every phone send carries the session's settings, decided
 * per field by {@link resolveTurnSettings}. The chips render from the same
 * function, so what they show is what is sent.
 */
import type { ChatSnapshot } from "../client";
import { CLAUDE_CODE_BACKEND_ID } from "../client/claudeModels";
import { asRecord, bool, str } from "../client/decode";
import type { SessionModel, SessionSettings } from "./sessionSettings";

/** Per field: `undefined` is unknown; a `null` model is the host default. */
export interface FieldSettings {
  plan?: boolean;
  model?: SessionModel | null;
}

/** What the host reports. */
export type HostSettings = FieldSettings;
/** What the user tapped on the chips since the last send. */
export type Tapped = FieldSettings;

/** What a message carries, and what the chips show. `null` model: the host default. */
export interface Resolved {
  plan: boolean;
  model: SessionModel | null;
}

/**
 * Decode `turn_settings`; `null` when absent (an older host, or a session it
 * knows nothing about). The label is the model id until the chat finds the
 * model in its list. A model without a backend id (the standalone server runs
 * only Claude Code) is a Claude Code model.
 */
export function hostSettingsOf(snapshot: ChatSnapshot | unknown): HostSettings | null {
  const ts = asRecord(asRecord(snapshot)?.turn_settings);
  if (!ts) return null;
  const out: HostSettings = {};
  const plan = bool(ts, "plan_mode");
  if (plan !== null) out.plan = plan;
  if ("model" in ts) {
    const model = str(ts, "model");
    if (model !== null) {
      out.model = { backend_id: str(ts, "backend_id") ?? CLAUDE_CODE_BACKEND_ID, model, label: model, reported: true };
    } else if (ts.model === null) {
      out.model = null;
    }
  }
  return out.plan === undefined && out.model === undefined ? null : out;
}

/**
 * Plan mode and model, each field on its own, first known of:
 * 1. what the user tapped since the last send;
 * 2. what the host reports;
 * 3. what this phone remembers (`sessionSettings.ts`), unless `isListed` says the
 *    remembered model is no longer offered;
 * 4. plan off, the host default model.
 */
export function resolveTurnSettings({
  tapped,
  reported,
  remembered,
  isListed,
}: {
  tapped: Tapped;
  reported: HostSettings | null;
  remembered: SessionSettings;
  isListed?: (m: SessionModel) => boolean;
}): Resolved {
  const plan = tapped.plan ?? reported?.plan ?? remembered.plan ?? false;
  let model: SessionModel | null;
  if (tapped.model !== undefined) model = tapped.model;
  else if (reported && reported.model !== undefined) model = reported.model;
  else if (remembered.model && (!isListed || isListed(remembered.model))) model = remembered.model;
  else model = null;
  return { plan, model };
}

/**
 * The taps left after a send that went out with `atSend`: each field still
 * holding the value it had at send time was sent and is dropped; a field
 * tapped since stays for the next message.
 */
export function clearSentTaps(current: Tapped, atSend: Tapped): Tapped {
  const left: Tapped = {};
  if (current.plan !== undefined && current.plan !== atSend.plan) left.plan = current.plan;
  if (current.model !== undefined && current.model !== atSend.model) left.model = current.model;
  return left;
}

/** The `send_chat_message` / `send_chat_photos` params for `r`. */
export function sendParams(r: Resolved): { plan_mode?: true; model?: string; backend_id?: string } {
  return {
    ...(r.plan ? { plan_mode: true as const } : {}),
    ...(r.model ? { model: r.model.model, backend_id: r.model.backend_id } : {}),
  };
}

/**
 * How long a send waits to re-read the session's settings from the host. A
 * slower or failed read sends with what the phone already has.
 */
export const SETTINGS_REREAD_MS = 1500;

/** Whether `m` is among `choices`; an empty or unknown list lists everything. */
export function listedIn(choices: readonly { id: string }[] | undefined): (m: SessionModel) => boolean {
  return (m) => !choices || choices.length === 0 || choices.some((c) => c.id === `${m.backend_id}/${m.model}`);
}

/** `promise`'s value, or `undefined` when it fails or takes longer than `ms`. */
export function withinMs<T>(promise: Promise<T>, ms: number): Promise<T | undefined> {
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(undefined), ms);
    promise.then(
      (v) => {
        clearTimeout(timer);
        resolve(v);
      },
      () => {
        clearTimeout(timer);
        resolve(undefined);
      },
    );
  });
}

/**
 * Re-read the session's settings right before a send. `undefined`: no answer
 * in time (keep what is known); `null`: the host reports nothing.
 */
export async function rereadReport(
  getSnapshot: () => Promise<unknown>,
  ms: number = SETTINGS_REREAD_MS,
): Promise<HostSettings | null | undefined> {
  const snap = await withinMs(getSnapshot(), ms);
  return snap === undefined ? undefined : hostSettingsOf(snap);
}

const chains = new Map<string, Promise<unknown>>();

/** Run `task` after every earlier task with the same `key`, so sends to one chat keep their order. */
export function inOrder<T>(key: string, task: () => Promise<T>): Promise<T> {
  const run = (chains.get(key) ?? Promise.resolve()).then(task, task);
  const tail = run.then(
    () => undefined,
    () => undefined,
  );
  chains.set(key, tail);
  void tail.then(() => {
    if (chains.get(key) === tail) chains.delete(key);
  });
  return run;
}
