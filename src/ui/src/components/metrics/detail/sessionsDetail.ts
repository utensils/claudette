import type { TFunction } from "i18next";
import type { SessionRow, SessionsDetail } from "../../../types/metrics";
import { formatCount } from "../../../utils/format";
import { localDate, repoSeriesKey, rowTarget } from "./sessionRows";
import { splitStack, totalStack } from "./splitSeries";
import type { DetailRow, MetricDetailData } from "./types";

const TOTAL_KEY = "sessions";

/** Product names for the backend kinds Claudette ships; any other kind
 *  shows as stored. Names, so not translated. */
const BACKEND_NAMES: Readonly<Record<string, string>> = {
  anthropic: "Claude",
  ollama: "Ollama",
  openai_api: "OpenAI API",
  codex_subscription: "Codex subscription",
  codex_native: "Codex",
  antigravity: "Antigravity",
  grok: "Grok Build",
  custom_anthropic: "Custom (Anthropic API)",
  custom_openai: "Custom (OpenAI API)",
  custom_acp: "Custom (ACP)",
};

export function backendName(kind: string): string {
  return BACKEND_NAMES[kind] ?? kind;
}

function sessionRow(r: SessionRow, t: TFunction<"dashboard">, formatInstant: (iso: string) => string): DetailRow {
  return {
    id: r.agentSessionId,
    ...rowTarget(r, { deleted: t("detail_hint_deleted"), unlinked: t("detail_hint_unlinked") }),
    date: localDate(r.startedAt),
    cells: {
      session: r.workspaceName ?? t("detail_workspace_deleted"),
      repository: r.repositoryName ?? t("detail_repo_removed"),
      turns: r.turnCount,
      started: formatInstant(r.startedAt),
    },
  };
}

/**
 * The Sessions modal's chart and list from a `SessionsDetail`. Each day
 * stacks sessions started that day by the split. By model or backend, a
 * session counts under the one its turns used most; sessions no turn can
 * be tied to (from before per-turn usage, deleted workspaces, chats that
 * have moved on) are one "Unattributed" series.
 */
export function sessionsDetailData(
  d: SessionsDetail,
  split: string,
  t: TFunction<"dashboard">,
  formatInstant: (iso: string) => string,
): MetricDetailData {
  const size = (n: number) => n;
  let stack;
  if (split === "repository") {
    const repoName = new Map(d.repositories.map((r) => [r.repositoryId, r.name]));
    stack = splitStack(
      d.daily,
      size,
      {
        label: (key) => repoName.get(key) ?? t("detail_repo_removed"),
        unplaced: t("detail_series_unattributed"),
        other: t("detail_series_other"),
      },
      repoSeriesKey(d.repositories),
    );
  } else if (split === "model" || split === "backend") {
    stack = splitStack(d.daily, size, {
      label: split === "backend" ? backendName : (key) => key,
      unplaced: t("detail_series_unattributed"),
      other: t("detail_series_other"),
    });
  } else {
    stack = totalStack(d.daily, size, TOTAL_KEY, t("metric_sessions"));
  }

  const rows = d.sessions.rows;
  return {
    value: formatCount(d.total),
    ...stack,
    rows: rows.map((r) => sessionRow(r, t, formatInstant)),
    rowTotal: d.sessions.total,
    rowsCappedNote: t("detail_sessions_rows_capped", { shown: rows.length, total: d.sessions.total }),
  };
}
