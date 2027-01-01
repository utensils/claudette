import { useId, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import type { Repository } from "../../../types/repository";
import type { ListedWorkflow, WorkflowList as Listing, WorkflowSource } from "../../../types/workflowDefinitions";
import { Button, Icon, Surface } from "../../ui";
import { startable } from "../start/startModel";
import { readWorkflow } from "../map";
import { revealHidden } from "../../../utils/revealInvisible";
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
  type BotView,
  type Row,
} from "./pageModel";
import { RepoPolicy } from "./RepoPolicy";
import styles from "./Workflows.module.css";

interface WorkflowListProps {
  rows: Row[];
  list: Listing;
  bots: BotView | null;
  repositories: Repository[];
  repository: Repository | null;
  onOpen: (key: string) => void;
  onRun: (listed: ListedWorkflow) => void;
  onCopied: () => void;
}

/** Yours, From this repository, Built in. */
export function WorkflowList({ rows, list, bots, repositories, repository, onOpen, onRun, onCopied }: WorkflowListProps) {
  const { t } = useTranslation("workflows");
  const id = useId();
  const setRepository = useAppStore((s) => s.setWorkflowsRepositoryId);

  const group = (source: WorkflowSource) => {
    const mine = rows.filter((r) => r.listed.source === source);
    if (mine.length === 0) return <p className={styles.hint}>{t(`empty.${source}`)}</p>;
    return (
      <Surface as="ul" className={styles.list}>
        {mine.map((row) => (
          <WorkflowRow
            key={row.key}
            row={row}
            bots={bots}
            onOpen={onOpen}
            onRun={repository ? onRun : undefined}
          />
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
                    {t("repository_problem", { message: revealHidden(list.repository_problem) })}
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

function WorkflowRow({
  row,
  bots,
  onOpen,
  onRun,
}: {
  row: Row;
  bots: BotView | null;
  onOpen: (key: string) => void;
  onRun?: (listed: ListedWorkflow) => void;
}) {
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
  const summary = summaryOf(model, bots);
  const asks =
    summary.asks === "usual" ? t("summary.asks", { count: summary.gates }) : t(`summary.asks_${summary.asks}`);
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
                  {issueText(t, tMap, issue)}
                </p>
              ))}
            </>
          ) : (
            <p className={styles.meta}>
              {[
                t("summary.steps", { count: summary.steps }),
                asks,
                summary.neverEdits ? t("summary.read_only") : null,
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
          {listed.origin_path && <p className={styles.path}>{revealHidden(listed.origin_path)}</p>}
        </div>
      </div>
      <IconStrip steps={strip} />
      {onRun && startable(listed) && (
        <Button
          size="sm"
          data-run={`${row.listed.source}:${listed.id}`}
          aria-label={t("run_named", { title: revealHidden(titleOf(definition, listed)) || t("untitled") })}
          icon={<Icon name="play" size={14} />}
          onClick={() => onRun(listed)}
        >
          {t("start.run")}
        </Button>
      )}
    </li>
  );
}
