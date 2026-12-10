import { arr, asRecord, bool, num, str } from "../client/decode";
import type { ModelList, PlanWindow, ProviderPlanLimits } from "../client";

// Defensive readers for A3's replies (#1208). The wire types are A3's own, in `client/provisional.ts`; these
// read them field by field so that a reply the screen cannot understand is reported instead of shown as zeros.

export type UsageRangeKey = "today" | "30d";

/** One row of cost by model. A GUESS: A3 reserves `usage_by_model` and has not fixed a shape. */
export interface ModelCost {
  model: string;
  cost: number | null;
}

/** One window as shown: a field the host left out stays null rather than becoming zero. */
export interface ShownRange {
  cost_usd: number;
  sessions: number;
  /** 0 to 1, or null when the host sent none. */
  success_rate: number | null;
  tokens: number;
  /** Only when the host advertises `usage_by_model`; shape guessed (see `ModelCost`). */
  by_model: ModelCost[] | null;
}

export type ShownUsage = Record<UsageRangeKey, ShownRange>;

function decodeRange(raw: unknown): ShownRange | null {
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
    success_rate: num(o, "success_rate"),
    tokens: (num(o, "input_tokens") ?? 0) + (num(o, "output_tokens") ?? 0),
    by_model: byModel,
  };
}

/** `{today, "30d"}`; `null` when the reply is not that. */
export function decodeUsageSummary(raw: unknown): ShownUsage | null {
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


export function decodeModelList(raw: unknown): ModelList | null {
  const o = asRecord(raw);
  if (!o || !Array.isArray(o.backends)) return null;
  return {
    default_backend_id: str(o, "default_backend_id") ?? "",
    backends: o.backends.flatMap((b) => {
      const r = asRecord(b);
      const id = r && str(r, "id");
      if (!r || !id) return [];
      return [
        {
          id,
          label: str(r, "label") ?? id,
          kind: str(r, "kind") ?? "",
          default_model: str(r, "default_model"),
          models: arr(r, "models").flatMap((m) => {
            const e = asRecord(m);
            const mid = e && str(e, "id");
            return e && mid ? [{ id: mid, label: str(e, "label") ?? mid, context_window_tokens: num(e, "context_window_tokens") ?? 0 }] : [];
          }),
          supports_thinking: bool(r, "supports_thinking") === true,
          supports_effort: bool(r, "supports_effort") === true,
          supports_fast_mode: bool(r, "supports_fast_mode") === true,
          reasoning: str(r, "reasoning") ?? "",
        },
      ];
    }),
  };
}
