import { arr, asRecord, bool, num, str } from "./decode";

// A3's wire contract (#1208: `get_usage_summary`, `get_plan_limits`,
// `list_models`, `send_chat_photos`), read defensively. A3 is not merged
// into `feat/mobile`, whose `provisional.ts` still carries the guesses made
// before it. Names here are A3's own, so that when it merges this file can
// shrink to the decoders and import the types from `provisional.ts`. It is
// deliberately not exported from `./index`, so the two never collide.

export const USAGE_SUMMARY_FEATURE = "usage_summary";
export const PLAN_LIMITS_FEATURE = "plan_limits";
export const MODEL_LIST_FEATURE = "model_list";
export const PHOTO_ATTACHMENTS_FEATURE = "photo_attachments";
/** Reserved: no host advertises it yet. */
export const USAGE_BY_MODEL_FEATURE = "usage_by_model";

export type UsageRangeKey = "today" | "30d";

/** One row of cost by model. A GUESS: A3 reserves `usage_by_model` and has not fixed a shape (it says `UsageBreakdownRow`, camelCase). */
export interface ModelCost {
  model: string;
  cost: number | null;
}

export interface RangeUsage {
  cost_usd: number;
  sessions: number;
  /** 0 to 1. */
  success_rate: number;
  tokens: number;
  /** Only when the host advertises `usage_by_model`; shape guessed (see `ModelCost`). */
  by_model: ModelCost[] | null;
}

export type UsageSummary = Record<UsageRangeKey, RangeUsage>;

export interface PlanWindow {
  key: string;
  label: string;
  /** 0 to 100; null for an unbounded readout. */
  percent_used: number | null;
  resets_at_ms: number | null;
  display: string;
  exhausted: boolean;
}

export interface ProviderPlanLimits {
  provider: string;
  available: boolean;
  /** `"not_loaded"`, `"not_signed_in"`, `"fetch_failed"`, or a newer reason. */
  reason: string | null;
  plan: string | null;
  windows: PlanWindow[];
  fetched_at_ms: number | null;
}

function decodeRange(raw: unknown): RangeUsage | null {
  const o = asRecord(raw);
  if (!o) return null;
  const cost = num(o, "cost_usd");
  const sessions = num(o, "sessions");
  if (cost === null || sessions === null) return null;
  const byModel = Array.isArray(o.by_model)
    ? o.by_model.flatMap((r): ModelCost[] => {
        const row = asRecord(r);
        const model = row && str(row, "model");
        return row && model ? [{ model, cost: num(row, "cost") ?? num(row, "cost_usd") }] : [];
      })
    : null;
  return {
    cost_usd: cost,
    sessions,
    success_rate: num(o, "success_rate") ?? 0,
    tokens: (num(o, "input_tokens") ?? 0) + (num(o, "output_tokens") ?? 0),
    by_model: byModel,
  };
}

/** `{today, "30d"}`; `null` when the reply is not that. */
export function decodeUsageSummary(raw: unknown): UsageSummary | null {
  const o = asRecord(raw);
  const today = o && decodeRange(o.today);
  const month = o && decodeRange(o["30d"]);
  return today && month ? { today, "30d": month } : null;
}

export function decodePlanLimits(raw: unknown): ProviderPlanLimits[] | null {
  const o = asRecord(raw);
  if (!o || !Array.isArray(o.providers)) return null;
  return o.providers.flatMap((p): ProviderPlanLimits[] => {
    const r = asRecord(p);
    const provider = r && str(r, "provider");
    if (!r || !provider) return [];
    return [
      {
        provider,
        available: bool(r, "available") === true,
        reason: str(r, "reason"),
        plan: str(r, "plan"),
        fetched_at_ms: num(r, "fetched_at_ms"),
        windows: arr(r, "windows").flatMap((w): PlanWindow[] => {
          const win = asRecord(w);
          const label = win && str(win, "label");
          return win && label
            ? [{
                key: str(win, "key") ?? label,
                label,
                percent_used: num(win, "percent_used"),
                resets_at_ms: num(win, "resets_at_ms"),
                display: str(win, "display") ?? "",
                exhausted: bool(win, "exhausted") === true,
              }]
            : [];
        }),
      },
    ];
  });
}


// ---------- list_models and send_chat_photos ----------

export interface ModelEntry {
  id: string;
  label: string;
}

export interface BackendEntry {
  id: string;
  label: string;
  kind: string;
  default_model: string | null;
  /** Empty for the built-in Claude Code backend (`anthropic`): its models are `CLAUDE_CODE_MODELS`. */
  models: ModelEntry[];
}

export interface ModelList {
  backends: BackendEntry[];
  default_backend_id: string | null;
}

export function decodeModelList(raw: unknown): ModelList | null {
  const o = asRecord(raw);
  if (!o || !Array.isArray(o.backends)) return null;
  return {
    default_backend_id: str(o, "default_backend_id"),
    backends: o.backends.flatMap((b): BackendEntry[] => {
      const r = asRecord(b);
      const id = r && str(r, "id");
      if (!r || !id) return [];
      return [
        {
          id,
          label: str(r, "label") ?? id,
          kind: str(r, "kind") ?? "",
          default_model: str(r, "default_model"),
          models: arr(r, "models").flatMap((m): ModelEntry[] => {
            const e = asRecord(m);
            const mid = e && str(e, "id");
            return e && mid ? [{ id: mid, label: str(e, "label") ?? mid }] : [];
          }),
        },
      ];
    }),
  };
}

/** Host limits for `send_chat_photos` (PNG, JPEG, GIF or WebP, by content). */
export const PHOTO_LIMITS = {
  maxBytesPerPhoto: 3_932_160,
  maxPhotos: 4,
  maxTotalBytes: 9 * 1024 * 1024,
} as const;
