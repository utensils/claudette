import { useTranslation } from "react-i18next";
import { LoadingLabel, ToggleChip } from "../../ui";
import type { DocumentDecision, DocumentStatus } from "../../../types/documents";
import { StatusChip } from "../status/StatusChip";
import { DOCUMENT_STATUSES, statusKey } from "../status/statusModel";
import { harnessLabel } from "./libraryModel";
import {
  DECISIONS_LIMIT,
  decisionKey,
  formatDecisionDate,
  isSupersededDecision,
  type DecisionsViewFilters,
} from "./decisionsModel";
import { useDecisions } from "./useDecisions";
import styles from "./DecisionsView.module.css";

export interface DecisionsViewProps {
  filters: DecisionsViewFilters;
  /** The repository "This repo" would limit to; `null` when there is none. */
  currentRepositoryId: string | null;
  onFiltersChange: (patch: Partial<DecisionsViewFilters>) => void;
  /** Open a document's review view. */
  onOpen: (documentId: string) => void;
}

/** Library › Decisions: every decision block of every document's current
 *  version, newest first, as a table. The backend filters and orders; this
 *  draws. */
export function DecisionsView({
  filters,
  currentRepositoryId,
  onFiltersChange,
  onOpen,
}: DecisionsViewProps) {
  const { t, i18n } = useTranslation("documents");
  const { data } = useDecisions(filters);
  const thisRepo = filters.repositoryId !== null;
  const filtered = filters.status !== null || thisRepo;

  return (
    <div className={styles.view} data-testid="documents-decisions">
      <div className={styles.toolbar}>
        <select
          className={styles.select}
          aria-label={t("decisions.filter_status")}
          value={filters.status ?? ""}
          onChange={(e) =>
            onFiltersChange({ status: (e.target.value || null) as DocumentStatus | null })
          }
        >
          <option value="">{t("decisions.all_statuses")}</option>
          {DOCUMENT_STATUSES.map((status) => (
            <option key={status} value={status}>
              {t(statusKey(status))}
            </option>
          ))}
        </select>
        <ToggleChip
          pressed={thisRepo}
          disabled={currentRepositoryId === null && !thisRepo}
          title={currentRepositoryId === null && !thisRepo ? t("decisions.no_repo") : undefined}
          onPressedChange={(on) => onFiltersChange({ repositoryId: on ? currentRepositoryId : null })}
        >
          {t("decisions.this_repo")}
        </ToggleChip>
      </div>

      {data.status === "loading" && <LoadingLabel />}

      {data.status === "error" && (
        <p className={styles.error} role="alert">
          {t("decisions.load_failed", { message: data.message })}
        </p>
      )}

      {data.status === "ready" && data.decisions.length === 0 && (
        <div className={styles.empty} data-testid="decisions-empty">
          <p className={styles.emptyTitle}>
            {filtered ? t("decisions.no_results_title") : t("decisions.empty_title")}
          </p>
          <p className={styles.emptyBody}>
            {filtered ? t("decisions.no_results_body") : t("decisions.empty_body")}
          </p>
        </div>
      )}

      {data.status === "ready" && data.stale && (
        <p className={styles.error} role="status">
          {t("decisions.stale")}
        </p>
      )}

      {data.status === "ready" && data.decisions.length > 0 && (
        <>
          {data.decisions.length >= DECISIONS_LIMIT && (
            <p className={styles.note} aria-live="polite">
              {t("decisions.showing_first", { count: data.decisions.length })}
            </p>
          )}
          <table className={styles.table} role="table" aria-label={t("decisions.table_label")}>
            <thead role="rowgroup">
              <tr role="row">
                <th scope="col" role="columnheader">{t("decisions.col_decision")}</th>
                <th scope="col" role="columnheader">{t("decisions.col_status")}</th>
                <th scope="col" role="columnheader">{t("decisions.col_document")}</th>
                <th scope="col" role="columnheader">{t("decisions.col_written_by")}</th>
                <th scope="col" role="columnheader">{t("decisions.col_date")}</th>
                <th scope="col" role="columnheader">{t("decisions.col_superseded_by")}</th>
              </tr>
            </thead>
            <tbody role="rowgroup">
              {data.decisions.map((d) => (
                <DecisionRow
                  key={decisionKey(d)}
                  decision={d}
                  locale={i18n.language}
                  onOpen={onOpen}
                />
              ))}
            </tbody>
          </table>
        </>
      )}
    </div>
  );
}

function DecisionRow({
  decision: d,
  locale,
  onOpen,
}: {
  decision: DocumentDecision;
  locale: string;
  onOpen: (documentId: string) => void;
}) {
  const { t } = useTranslation("documents");
  return (
    <tr role="row" className={styles.row} data-superseded={isSupersededDecision(d) ? "true" : undefined}>
      <th scope="row" role="rowheader" className={styles.decision} data-label={t("decisions.col_decision")}>
        <div className={styles.decisionBody}>
          <button
            type="button"
            className={styles.link}
            data-doc-id={d.document.id}
            onClick={() => onOpen(d.document.id)}
          >
            {d.decided}
          </button>
          <span className={styles.because}>{d.because}</span>
        </div>
      </th>
      <td role="cell" data-label={t("decisions.col_status")}>
        <StatusChip status={d.status} />
      </td>
      <td role="cell" className={styles.documentCell} data-label={t("decisions.col_document")}>
        <span className={styles.docTitle}>{d.document.title}</span>
      </td>
      <td role="cell" data-label={t("decisions.col_written_by")}>
        {d.written_by ? harnessLabel(d.written_by) : <Dash label={t("decisions.unknown_author")} />}
      </td>
      <td role="cell" className={styles.mono} data-label={t("decisions.col_date")}>
        <time dateTime={d.written_at}>{formatDecisionDate(d.written_at, locale)}</time>
      </td>
      <td role="cell" data-label={t("decisions.col_superseded_by")}>
        {d.superseded_by ? (
          <button
            type="button"
            className={`${styles.link} ${styles.supersededLink}`}
            aria-label={t("decisions.open_superseding", { title: d.superseded_by.title })}
            onClick={() => d.superseded_by && onOpen(d.superseded_by.id)}
          >
            {d.superseded_by.title}
          </button>
        ) : (
          <Dash label={t("decisions.not_superseded")} />
        )}
      </td>
    </tr>
  );
}

/** An em dash for "nothing here", with the meaning for screen readers. */
function Dash({ label }: { label: string }) {
  return (
    <span className={styles.none}>
      <span aria-hidden="true">{"\u2014"}</span>
      <span className={styles.srOnly}>{label}</span>
    </span>
  );
}
