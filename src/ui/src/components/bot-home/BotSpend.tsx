import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { getSessionCost } from "../../services/tauri/metrics";
import { formatCost } from "../../utils/format";
import { storedTimeMs } from "../chat/proposalPlacement";
import { StatTile } from "../ui";
import type { BotTask } from "./botHomeModel";

export function sessionIds(tasks: BotTask[], midnight: number) {
  const ids = new Set<string>();
  for (const { run } of tasks) {
    if (!(storedTimeMs(run.created_at) >= midnight)) continue;
    // Count earlier attempts too, but never the chat that called the bots.
    for (const { chat_session_id: id } of run.agents) {
      if (id && id !== run.origin_session_id) ids.add(id);
    }
  }
  return [...ids].sort();
}

async function subtotal(ids: string[], signal: AbortSignal) {
  let usd: number | null = null;
  let partial = false;
  let estimated = false;
  let next = 0;
  async function worker() {
    while (next < ids.length && !signal.aborted) {
      const cost = await getSessionCost(ids[next++]).catch(() => null);
      if (cost?.costUsd == null) {
        partial = true;
        continue;
      }
      usd = (usd ?? 0) + cost.costUsd;
      partial ||= cost.unpricedTurns > 0;
      estimated ||= cost.hasEstimated;
    }
  }
  await Promise.all(Array.from({ length: Math.min(3, ids.length) }, worker));
  return { usd, partial, estimated };
}

export function BotSpend({ tasks, midnight, refresh, finished }: { tasks: BotTask[]; midnight: number; refresh: number; finished: number }) {
  const { t } = useTranslation("botHome");
  const ids = JSON.stringify(sessionIds(tasks, midnight));
  const [result, setResult] = useState<(Awaited<ReturnType<typeof subtotal>> & { ids: string }) | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    void subtotal(JSON.parse(ids), controller.signal).then((cost) => {
      if (!controller.signal.aborted) setResult({ ids, ...cost });
    });
    return () => controller.abort();
  }, [ids, refresh, finished]);

  const cost = result?.ids === ids ? result : null;
  const metric = cost?.usd == null ? "–" : formatCost(cost.usd);
  const flags = [t("startedToday"), cost?.partial && t("partial"), cost?.estimated && t("estimate")].filter(Boolean);
  return (
    <StatTile
      caption={t("spend")}
      metric={cost?.estimated && cost.usd != null ? "≈" + metric : metric}
      context={<span title={[t("spendHint"), ...flags.slice(1)].join(" ")}>{flags.join(" · ")}</span>}
    />
  );
}
