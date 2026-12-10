/**
 * A chat session's plan mode and model as the host reports them: the
 * optional `turn_settings` object of `get_chat_snapshot`
 * (`claudette::chat_turn_settings` on the host).
 *
 * A message sent without `plan_mode` / `model` runs with plan mode off on the
 * default model, so the chat sends these values back with each message. The
 * host reports what the session's last turn ran with, plan mode off once a
 * plan is approved, and a plan mode or model picked on the desktop since. A
 * field it does not know is absent, and an older host sends no object at all:
 * then the chat falls back to what this phone remembers (`sessionSettings.ts`).
 *
 * A report wins over the phone's own choice only when it is new: it differs
 * from the last report the chat saw and is not just the echo of the phone's
 * own last send. So a chip the user changed but has not sent survives a
 * refetch that brings nothing new.
 */
import type { ChatSnapshot } from "../client";
import { CLAUDE_CODE_BACKEND_ID } from "../client/claudeModels";
import { asRecord, bool, str } from "../client/decode";
import type { SessionModel, SessionSettings } from "./sessionSettings";

/** What the host reports; `undefined` fields are unknown, a `null` model is the host default. */
export interface HostSettings {
  plan?: boolean;
  model?: SessionModel | null;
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

const sameModel = (a: SessionModel | null | undefined, b: SessionModel | null | undefined) =>
  (a ?? null) === null ? (b ?? null) === null : !!b && a!.backend_id === b.backend_id && a!.model === b.model;

/** Whether two reports say the same thing. */
export function sameReport(a: HostSettings | null, b: HostSettings | null): boolean {
  if (!a || !b) return a === b;
  return a.plan === b.plan && (a.model === undefined ? b.model === undefined : b.model !== undefined && sameModel(a.model, b.model));
}

/**
 * Whether `report` only repeats what this phone last sent: the same plan mode
 * and, when the phone named a model, that model. A message sent with no model
 * runs on the host default, whatever id the host reports for it.
 */
export function echoesSend(report: HostSettings, sent: SessionSettings | null): boolean {
  if (!sent) return false;
  if (report.plan !== undefined && report.plan !== (sent.plan ?? false)) return false;
  if (report.model === undefined || !sent.model) return true;
  return sameModel(report.model, sent.model);
}

/**
 * What a new report changes: the fields it knows, when it is new (see the
 * module comment); `null` when the chat should keep what it shows.
 */
export function newReport(
  report: HostSettings | null,
  lastSeen: HostSettings | null,
  lastSent: SessionSettings | null,
): HostSettings | null {
  if (!report || sameReport(report, lastSeen) || echoesSend(report, lastSent)) return null;
  return report;
}
