import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { dismissFactoryProposal, factorySetupEstimate } from "../../services/tauri";
import { factoryErrorMessage } from "../../utils/factoryError";
import type { Estimate, FactoryProposal } from "../../types/factory";
import { Button, Icon } from "../ui";
import { openFactoryBoard } from "../factory/openFactory";
import { wholeUsd } from "../factory/start/setupModel";
import styles from "./FactoryProposalCard.module.css";

const SHOWN = 4;
const DEFAULT_WORKERS = 3;

/**
 * What an agent proposed with `propose_factory`, as a card the owner answers.
 * "Set up factory" only opens the setup sheet, prefilled; creating a factory
 * is the sheet's job and takes a click there. Nothing here starts anything.
 */
export function FactoryProposalCard({ proposal }: { proposal: FactoryProposal }) {
  const { t, i18n } = useTranslation("factoryStart");
  const [expanded, setExpanded] = useState(false);
  const [estimate, setEstimate] = useState<Estimate | null>(null);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { payload } = proposal;
  const tasks = payload.tasks;
  const shown = expanded ? tasks : tasks.slice(0, SHOWN);
  const riskyCount = tasks.filter((x) => x.risk === "risky").length;
  const workers = payload.max_workers ?? DEFAULT_WORKERS;
  const open = proposal.status === "open";
  const accepted = proposal.status === "accepted" ? proposal.factory_id : null;
  const factory = useAppStore((s) => s.factories.find((f) => f.id === accepted));
  const factoryTasks = useAppStore((s) => (accepted ? s.tasksByFactory[accepted] : undefined));
  const neverStarted = useAppStore((s) => (accepted ? s.statusByFactory[accepted]?.never_started : undefined));

  // The accepted card reads the factory it made: read it if the store lacks it.
  useEffect(() => {
    if (!accepted) return;
    const s = useAppStore.getState();
    void s.loadFactory(accepted);
    void s.loadFactoryStatus(accepted);
  }, [accepted]);

  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    factorySetupEstimate(proposal.repository_id, tasks.length, riskyCount, workers)
      .then((value) => {
        if (!cancelled) setEstimate(value);
      })
      .catch(() => {
        if (!cancelled) setEstimate(null);
      });
    return () => {
      cancelled = true;
    };
  }, [open, proposal.repository_id, tasks.length, riskyCount, workers]);

  const setUp = () => {
    useAppStore.getState().openModal("createFactory", {
      repoId: proposal.repository_id,
      goal: payload.goal,
      ...(payload.name ? { name: payload.name } : {}),
      tasks: payload.tasks,
      proposalId: proposal.id,
      sourceChatSessionId: proposal.chat_session_id,
      maxWorkers: payload.max_workers,
    });
  };

  const keep = async () => {
    setPending(true);
    setError(null);
    try {
      useAppStore.getState().upsertFactoryProposal(await dismissFactoryProposal(proposal.id));
    } catch (err) {
      setError(t("proposal.dismiss_failed", { message: factoryErrorMessage(err) }));
    } finally {
      setPending(false);
    }
  };

  const openAccepted = async () => {
    if (!proposal.factory_id) return;
    const s = useAppStore.getState();
    await s.loadFactory(proposal.factory_id);
    const factory = useAppStore.getState().factories.find((f) => f.id === proposal.factory_id);
    if (factory) await openFactoryBoard(factory);
  };

  return (
    <section
      className={`${styles.card} ${proposal.status === "dismissed" ? styles.muted : ""}`}
      aria-label={t("proposal.label")}
      data-status={proposal.status}
    >
      <header className={styles.header}>
        <Icon name="fork" size={14} />
        <span className={styles.title}>{t("proposal.label")}</span>
        <span className={styles.muted}>{t("proposal.from_chat")}</span>
      </header>
      {proposal.status === "dismissed" && (
        <div className={styles.body}>
          <span>{t("proposal.kept")}</span>
        </div>
      )}
      {proposal.status === "accepted" && (
        <div className={styles.footer}>
          <span>
            {factory
              ? [
                  t(
                    factory.status === "paused" && neverStarted === true
                      ? "proposal.saved_draft"
                      : "proposal.started",
                    { name: factory.name },
                  ),
                  t("proposal.summary_tasks", { count: factoryTasks?.length ?? tasks.length }),
                  t("proposal.facts_workers", { count: factory.max_workers }),
                  factory.budget_usd != null
                    ? t("proposal.summary_budget", {
                        amount: wholeUsd(factory.budget_usd, i18n.language),
                      })
                    : null,
                ]
                  .filter(Boolean)
                  .join(" \u00b7 ")
              : t("proposal.accepted")}
          </span>
          {proposal.factory_id && (
            <Button size="sm" onClick={() => void openAccepted()}>
              {t("proposal.open_factory")}
            </Button>
          )}
        </div>
      )}
      {open && (
        <>
          <div className={styles.body}>
            <div>
              <span className={styles.label}>{t("proposal.goal")}</span>
              {payload.goal}
            </div>
            {tasks.length > 0 && (
              <div>
                <span className={styles.label}>{t("proposal.tasks_count", { count: tasks.length })}</span>
                <ul className={styles.tasks}>
                  {shown.map((task, i) => (
                    <li key={i} className={styles.task}>
                      <Icon name="check" size={14} />
                      <span>{task.title}</span>
                      {task.risk === "risky" && (
                        <span className={styles.riskTag}>
                          <Icon name="warning" size={14} />
                          {t("proposal.task_risky")}
                        </span>
                      )}
                    </li>
                  ))}
                </ul>
                {tasks.length > SHOWN && (
                  <button
                    type="button"
                    className={styles.more}
                    aria-expanded={expanded}
                    onClick={() => setExpanded((v) => !v)}
                  >
                    {expanded
                      ? t("proposal.show_fewer")
                      : `${t("proposal.more", { count: tasks.length - SHOWN })} · ${t("proposal.see_all")}`}
                  </button>
                )}
              </div>
            )}
            <div className={styles.facts}>
              {payload.max_workers != null && (
                <span>{t("proposal.facts_workers", { count: payload.max_workers })}</span>
              )}
              {estimate && (
                <span>
                  {t("proposal.facts_estimate", {
                    low: wholeUsd(estimate.low_usd, i18n.language),
                    high: wholeUsd(estimate.high_usd, i18n.language),
                    hours: `${Math.round(estimate.low_hours)}–${Math.round(estimate.high_hours)}`,
                  })}
                </span>
              )}
              <span>{t("proposal.facts_recipe")}</span>
            </div>
            {payload.reason && <div className={styles.why}>{t("proposal.why", { reason: payload.reason })}</div>}
          </div>
          {error && (
            <div className={styles.error} role="alert">
              {error}
            </div>
          )}
          <footer className={styles.footer}>
            <Button variant="primary" size="sm" onClick={setUp} disabled={pending}>
              {t("proposal.set_up")}
            </Button>
            <Button size="sm" onClick={() => void keep()} disabled={pending}>
              {t("proposal.keep")}
            </Button>
            <span className={styles.note}>{t("proposal.nothing_starts")}</span>
          </footer>
        </>
      )}
    </section>
  );
}
