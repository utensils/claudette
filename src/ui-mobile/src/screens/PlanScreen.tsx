import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Card, Chip, Composer, Icon, NavBar, PillButton, PillRow, StatusGlyph, TextInputRow } from "../design";
import {
  FEATURE,
  RpcFailure,
  toRpcError,
  useCan,
  useConnectionStatus,
  useFeatureGate,
  useLinkUps,
  useMobileClient,
} from "../client";
import { parsePlan, type ParsedPlan, type PlanRisk } from "../chat/plan";
import { pendingFromSnapshot, planOf } from "../chat/pending";
import { ConnectionBanner } from "../shell/ConnectionBanner";
import { Notice } from "../shell/Notice";
import { rememberSession } from "../chat/sessionSettings";
import { Screen } from "../shell/Screen";
import type { ActiveConnection } from "../types";
import styles from "./PlanScreen.module.css";

export interface PlanScreenProps {
  machine: ActiveConnection;
  chatSessionId: string;
  toolUseId: string;
  title: string | null;
  onBack: () => void;
  onPairAgain: () => void;
}

type Load =
  | { kind: "loading" }
  | { kind: "ready"; text: string; plan: ParsedPlan }
  | { kind: "gone" }
  | { kind: "error"; message: string };

const RISK_KEY = {
  migration: "risk_migration",
  destructive: "risk_destructive",
  secrets: "risk_secrets",
  production: "risk_production",
} as const satisfies Record<PlanRisk, string>;

/**
 * An agent's plan, to approve or send back. Numbered steps, a risk callout,
 * "Ask for changes" by text, Keep planning, and Approve and run. The plan is
 * read from the chat's pending controls, so it is the one the agent is blocked on.
 */
export function PlanScreen({ machine, chatSessionId, toolUseId, title, onBack, onPairAgain }: PlanScreenProps) {
  const { t } = useTranslation("plan");
  const client = useMobileClient();
  const session = client.session(machine.id);
  const status = useConnectionStatus(machine.id);
  const gate = useFeatureGate(machine.id, FEATURE.planApproval);
  // The role is known only once the host has said; until then nothing is hidden on role grounds.
  const canApprove = useCan(machine.id, FEATURE.planApproval, "submit_plan_approval");
  const linkUps = useLinkUps(machine.id);
  const [load, setLoad] = useState<Load>({ kind: "loading" });
  const [feedback, setFeedback] = useState("");
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);

  const connected = status?.state === "connected";

  // Read the plan on open and after every reconnect; a plan already on screen is kept while the link is down.
  useEffect(() => {
    if (!connected) return;
    let live = true;
    session.rpc
      .call("get_chat_snapshot", { chat_session_id: chatSessionId, limit: 1 })
      .then((snapshot) => {
        if (!live) return;
        const control = pendingFromSnapshot(snapshot).find((c) => c.kind === "plan" && c.toolUseId === toolUseId);
        if (!control) {
          setLoad({ kind: "gone" });
          return;
        }
        const text = planOf(control.input);
        setLoad({ kind: "ready", text, plan: parsePlan(text) });
      })
      .catch((e: unknown) => {
        if (live) setLoad((prev) => (prev.kind === "ready" ? prev : { kind: "error", message: toRpcError(e).message }));
      });
    return () => {
      live = false;
    };
  }, [session, chatSessionId, toolUseId, connected, linkUps]);

  const decide = useCallback(
    async (approved: boolean) => {
      setBusy(true);
      setFailure(null);
      try {
        await session.rpc.call("submit_plan_approval", {
          chat_session_id: chatSessionId,
          tool_use_id: toolUseId,
          approved,
          reason: approved ? undefined : feedback.trim() || undefined,
        });
        // An approved plan leaves plan mode: the chat's next message must not put the agent back in it.
        if (approved) rememberSession(machine.id, chatSessionId, { plan: false });
        void session.inbox.refresh();
        onBack();
      } catch (e) {
        const error = e instanceof RpcFailure ? e.error : toRpcError(e);
        if (error.kind === "no_longer_pending") {
          setLoad({ kind: "gone" });
          void session.inbox.refresh();
        } else {
          setFailure(error.message);
        }
      } finally {
        setBusy(false);
      }
    },
    [session, machine.id, chatSessionId, toolUseId, feedback, onBack],
  );

  let body;
  if (gate === "unsupported") {
    body = <Notice glyph="sleeping" title={t("unsupported_title")} body={t("unsupported_body", { name: machine.name })} />;
  } else if (load.kind === "ready") {
    body = <PlanBody plan={load.plan} text={load.text} failure={failure} />;
  } else if (load.kind === "gone") {
    body = (
      <Notice
        glyph="done"
        title={t("gone_title")}
        body={t("gone_body")}
        actions={
          <PillRow>
            <PillButton label={t("back")} onPress={onBack} />
          </PillRow>
        }
      />
    );
  } else if (load.kind === "error") {
    body = <Notice glyph="stopped" title={t("error_title")} body={load.message} />;
  } else {
    body = <Notice glyph="idle" title={t("loading_title")} body={t("loading_body")} />;
  }

  const canDecide = load.kind === "ready" && connected && gate === "supported" && !busy;

  return (
    <Screen
      header={<NavBar variant="compact" title={t("title")} subtitle={title ?? undefined} onBack={onBack} />}
      footer={
        load.kind === "ready" && gate === "supported" && !canApprove ? (
          <Composer>
            <p className={styles.viewOnly}>{t("view_only")}</p>
          </Composer>
        ) : load.kind === "ready" ? (
          <Composer>
            {/* The caption wraps at any text size; a placeholder inside a one-line field would be cut off. */}
            <p className={styles.askCaption} aria-hidden="true">
              {t("ask_label")}
            </p>
            <TextInputRow
              label={t("ask_label")}
              value={feedback}
              onChange={setFeedback}
              onSubmit={canDecide ? () => void decide(false) : undefined}
              disabled={!connected || busy}
            />
            <PillRow>
              <PillButton label={t("keep_planning")} variant="ghost" disabled={!canDecide} onPress={() => void decide(false)} />
              <PillButton label={t("approve_run")} variant="primary" disabled={!canDecide} onPress={() => void decide(true)} />
            </PillRow>
          </Composer>
        ) : undefined
      }
    >
      <ConnectionBanner connectionId={machine.id} name={machine.name} onPairAgain={onPairAgain} />
      {body}
    </Screen>
  );
}

function PlanBody({ plan, text, failure }: { plan: ParsedPlan; text: string; failure: string | null }) {
  const { t } = useTranslation("plan");
  const counts = [
    plan.steps.length > 0 ? t("count_steps", { count: plan.steps.length }) : null,
    plan.files > 0 ? t("count_files", { count: plan.files }) : null,
    plan.migrations > 0 ? t("count_migrations", { count: plan.migrations }) : null,
  ].filter((c): c is string => c !== null);

  return (
    <>
      {counts.length > 0 ? (
        <p className={styles.summary}>
          <StatusGlyph state="plan" size="sm" decorative />
          <span>{counts.join(" · ")}</span>
        </p>
      ) : null}
      {plan.intro ? <p className={styles.intro}>{plan.intro}</p> : null}
      {plan.steps.length > 0 ? (
        <ol className={styles.steps} aria-label={t("steps_label")}>
          {plan.steps.map((s, i) => (
            <li key={i} className={styles.step}>
              <span className={styles.number} aria-hidden="true">
                {i + 1}
              </span>
              <span className={styles.stepText}>
                <span className={styles.stepTitle}>{s.title}</span>
                {s.detail ? <span className={styles.stepDetail}>{s.detail}</span> : null}
              </span>
            </li>
          ))}
        </ol>
      ) : (
        <pre className={styles.raw}>{text || t("empty_plan")}</pre>
      )}
      {plan.risks.length > 0 ? (
        <Card as="section" className={styles.risk}>
          <Icon name="warning" size={16} />
          <span className={styles.riskText}>{plan.risks.map((r) => t(RISK_KEY[r])).join(" · ")}</span>
        </Card>
      ) : null}
      {failure ? (
        <div role="alert" className={styles.failure}>
          <Chip variant="bad" icon="warning">
            {t("decide_failed")}
          </Chip>
          <span>{failure}</span>
        </div>
      ) : null}
    </>
  );
}
