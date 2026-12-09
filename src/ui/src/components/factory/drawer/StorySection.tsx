import type { DeliveryMode, FactoryRun, TaskStory } from "../../../types/factory";
import { AgentStatus, Icon } from "../../ui";
import { agentLabel, reportSummary } from "../factoryModel";
import { RunReportDetails } from "../report/RunReportDetails";
import { STORY_FINDINGS_SHOWN, nextKey, storyRows, type StoryRow } from "./storyModel";
import { useDrawerFormat } from "./useDrawerFormat";
import styles from "./Drawer.module.css";

interface StorySectionProps {
  story: TaskStory | null;
  error: string | null;
  runs: readonly FactoryRun[];
  backends: readonly { id: string; label: string }[];
  deliveryMode?: DeliveryMode;
}

function Glyph({ row }: { row: StoryRow }) {
  return row.glyph.kind === "state" ? (
    <AgentStatus state={row.glyph.state} decorative />
  ) : (
    <Icon name={row.glyph.icon} size={14} />
  );
}

function RowText({ row, run, backends }: { row: StoryRow; run: FactoryRun | null; backends: StorySectionProps["backends"] }) {
  const { t, td, tfd } = useDrawerFormat();
  const params: Record<string, string | number> = { ...row.params };
  if (row.stages?.from) params.from = tfd(`stage.${row.stages.from}`);
  if (row.stages?.to) params.to = tfd(`stage.${row.stages.to}`);
  if (row.agent) {
    params.agent = agentLabel(row.agent.backend, row.agent.model, backends, t("story.default_agent"));
    params.role = row.params.fix ? t("story.fix_round", { fix: row.params.fix }) : tfd(`role_kind.${row.params.role}`);
  }
  const summary = run ? reportSummary(run.report) : null;
  return (
    <>
      <div>
        {row.label && <span className={`${styles.mono} ${styles.faint}`}>{row.label} </span>}
        {td(`story.${row.tkey}`, params)}
      </div>
      {row.checks && (
        <div className={styles.storyDetail}>
          {[
            row.checks.total > 0 ? t("story.checks", { passed: row.checks.passed, total: row.checks.total }) : null,
            row.checks.unverified > 0 ? t("story.unverified", { count: row.checks.unverified }) : null,
          ]
            .filter(Boolean)
            .join(" · ")}
        </div>
      )}
      {row.quote && <div className={styles.storyDetail}>{t("story.quote", { text: row.quote })}</div>}
      {row.findings.slice(0, STORY_FINDINGS_SHOWN).map((f, i) => (
        <div key={i} className={`${styles.storyDetail} ${styles.finding}`}>
          {f.priority && <span className={styles.priority}>{f.priority}</span>}
          <code className={styles.mono}>{f.location}</code>
          <span>{f.text}</span>
          {f.notBlocking && <span className={styles.notBlocking}>{t("story.not_blocking")}</span>}
        </div>
      ))}
      {row.findings.length > STORY_FINDINGS_SHOWN && (
        <div className={styles.storyDetail}>
          {t("story.more_findings", { count: row.findings.length - STORY_FINDINGS_SHOWN })}
        </div>
      )}
      {run && summary && <div className={styles.storyDetail}>{summary}</div>}
      {run && <RunReportDetails report={run.report} />}
    </>
  );
}

/**
 * One timeline of what happened to the task: the lead's decisions with the
 * reason quoted, stage moves, runs, review rounds with their blocking findings
 * inline, and your own actions; the last line says what comes next. A run row
 * opens to its full report. The older entries are not shown when the story
 * was cut to the newest.
 */
export function StorySection({ story, error, runs, backends, deliveryMode = "per_task_pr" }: StorySectionProps) {
  const { t, td, clock } = useDrawerFormat();
  const runById = new Map(runs.map((r) => [r.id, r]));
  const rows = story ? storyRows(story.entries) : [];
  return (
    <section className={styles.section} aria-label={t("story.title")} data-section="story">
      <h4 className={styles.sectionTitle}>{t("story.title")}</h4>
      {error && (
        <p className={styles.errorText} role="alert">
          {t("story.error", { message: error })}
        </p>
      )}
      {story?.truncated && (
        <p className={styles.note} data-truncated>
          {t("story.truncated", { n: story.entries.length })}
        </p>
      )}
      {story && rows.length === 0 && <p className={styles.note}>{t("story.empty")}</p>}
      {story && (
        <ol className={styles.story}>
          {rows.map((row) => (
            <li key={row.key} className={styles.storyRow} data-story-kind={row.tkey}>
              <span className={styles.glyph}>
                <Glyph row={row} />
              </span>
              <div className={styles.storyText}>
                <RowText row={row} run={row.runId ? (runById.get(row.runId) ?? null) : null} backends={backends} />
              </div>
              <span className={`${styles.mono} ${styles.storyTime}`}>{clock(row.at)}</span>
            </li>
          ))}
          <li className={`${styles.storyRow} ${styles.storyNext}`} data-story-next={story.next.kind}>
            <span className={styles.glyph}>
              <Icon name="clock" size={14} />
            </span>
            <div className={styles.storyText}>{td(`next.${nextKey(story.next, deliveryMode)}`)}</div>
            <span />
          </li>
        </ol>
      )}
    </section>
  );
}
