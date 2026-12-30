import { useId, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import type { ListedBot } from "../../../types/bots";
import type { Repository } from "../../../types/repository";
import type { WorkflowList as Listing, WorkflowSource } from "../../../types/workflowDefinitions";
import { Icon, Surface } from "../../ui";
import { readWorkflow } from "../map";
import { IconStrip } from "./IconStrip";
import { issueText } from "./issueText";
import {
  GROUPS,
  descriptionOf,
  localized,
  rawDefinition,
  stripOf,
  summaryOf,
  titleOf,
  troubledBots,
  type Row,
} from "./pageModel";
import { RepoPolicy } from "./RepoPolicy";
import styles from "./Workflows.module.css";

interface WorkflowListProps {
  rows: Row[];
  list: Listing;
  bots: ListedBot[] | null;
  repositories: Repository[];
  repository: Repository | null;
  onOpen: (key: string) => void;
  onCopied: () => void;
}

/** Yours, From this repository, Built in. */
export function WorkflowList({ rows, list, bots, repositories, repository, onOpen, onCopied }: WorkflowListProps) {
  const { t } = useTranslation("workflows");
  const id = useId();
  const setRepository = useAppStore((s) => s.setWorkflowsRepositoryId);

  const group = (source: WorkflowSource) => {
    const mine = rows.filter((r) => r.listed.source === source);
    if (mine.length === 0) return <p className={styles.hint}>{t(`empty.${source}`)}</p>;
    return (
      <Surface as="ul" className={styles.list}>
        {mine.map((row) => (
          <WorkflowRow key={row.key} row={row} bots={bots} onOpen={onOpen} />
        ))}
      </Surface>
    );
  };

  return (
    <>
      {GROUPS.map((source) => (
        <section key={source} className={styles.group} aria-labelledby={`${id}-${source}`}>
          <div className={styles.groupHead}>
            <h2 id={`${id}-${source}`} className={styles.groupTitle}>
              {t(`group.${source}`)}
            </h2>
            {source === "repository" && repository && (
              <label className={styles.picker}>
                <span>{t("repository")}</span>
                <select
                  className={styles.select}
                  data-field="repository"
                  value={repository.id}
                  onChange={(e) => setRepository(e.target.value)}
                >
                  {repositories.map((r) => (
                    <option key={r.id} value={r.id}>
                      {r.name}
                    </option>
                  ))}
                </select>
              </label>
            )}
          </div>
          {source === "repository" ? (
            !repository ? (
              <p className={styles.hint}>{t("no_repository")}</p>
            ) : (
              <>
                {list.repository_problem ? (
                  <p role="alert" className={styles.error}>
                    {t("repository_problem", { message: list.repository_problem })}
                  </p>
                ) : (
                  group(source)
                )}
                {list.repository_lua_workflow && (
                  <RepoPolicy policy={list.repository_lua_workflow} onCopied={onCopied} />
                )}
              </>
            )
          ) : (
            group(source)
          )}
        </section>
      ))}
    </>
  );
}

function WorkflowRow({ row, bots, onOpen }: { row: Row; bots: ListedBot[] | null; onOpen: (key: string) => void }) {
  const { t } = useTranslation("workflows");
  const { t: tMap } = useTranslation("workflowMap");
  const about = useId();
  const { listed } = row;
  const definition = useMemo(
    () => (listed.definition ? localized(t, listed.source, listed.definition) : rawDefinition(listed)),
    [t, listed],
  );
  const model = useMemo(() => readWorkflow(definition), [definition]);
  const strip = useMemo(() => stripOf(tMap, model), [tMap, model]);
  const summary = summaryOf(model);
  const description = descriptionOf(definition);
  const missing = bots ? troubledBots(bots, model) : [];
  const unreadable = listed.definition === null || listed.issues.length > 0;

  return (
    <li className={styles.row} data-workflow={`${listed.source}:${listed.id}`}>
      <div className={styles.rowMain}>
        <button
          type="button"
          className={styles.rowTitle}
          data-open={row.key}
          aria-describedby={about}
          onClick={() => onOpen(row.key)}
        >
          {titleOf(definition, listed) || t("untitled")}
        </button>
        <div id={about} className={styles.rowAbout}>
          {description && <p className={styles.rowDescription}>{description}</p>}
          {unreadable ? (
            <>
              <p className={styles.warning}>
                <Icon name="warning" size={14} />
                <span>{t("cannot_use")}</span>
              </p>
              {listed.issues.map((issue, i) => (
                <p key={i} className={styles.reason}>
                  {issueText(t, issue)}
                </p>
              ))}
            </>
          ) : (
            <p className={styles.meta}>
              {[
                t("summary.steps", { count: summary.steps }),
                summary.asks > 0 ? t("summary.asks", { count: summary.asks }) : t("summary.never_asks"),
                summary.editsFiles ? null : t("summary.read_only"),
              ]
                .filter(Boolean)
                .join(" · ")}
            </p>
          )}
          {listed.shadowed_by && (
            <p className={styles.warning}>
              <Icon name="warning" size={14} />
              <span>{t(`overridden.${listed.shadowed_by}`)}</span>
            </p>
          )}
          {missing.map(({ handle, trouble }) => (
            <p key={handle} className={styles.warning}>
              <Icon name="warning" size={14} />
              <span>{t(`bot.${trouble}`, { handle })}</span>
            </p>
          ))}
          {listed.origin_path && <p className={styles.path}>{listed.origin_path}</p>}
        </div>
      </div>
      <IconStrip steps={strip} />
    </li>
  );
}
