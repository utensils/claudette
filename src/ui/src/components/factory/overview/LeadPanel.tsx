import { useRef, useState, type FormEvent } from "react";
import { AgentStatus, Icon } from "../../ui";
import { useAppStore } from "../../../stores/useAppStore";
import { dispatchChatMessage } from "../../chat/chatMessageDispatch";
import { factoryErrorMessage } from "../../../utils/factoryError";
import type { FactoryOverview, FactoryStatusSnapshot } from "../../../types/factory";
import { agentLabel, formatAge } from "../factoryModel";
import { Panel } from "../shared/Panel";
import { leadAgentGlyph, leadDecisions, leadLine, overviewLeadState } from "./overviewModel";
import { StallControls } from "./StallControls";
import { useOverviewFormat } from "./useOverviewFormat";
import styles from "./FactoryOverview.module.css";

interface LeadPanelProps {
  factoryId: string;
  overview: FactoryOverview;
  snapshot: FactoryStatusSnapshot | undefined;
  now: number;
  onChanged: () => void;
}

/**
 * The lead: its state, its scrollable full decisions and a box to steer it. The box
 * sends through the same path as the Lead chat tab, so a held lead is woken
 * by the message exactly as it is there.
 */
export function LeadPanel({ factoryId, overview, snapshot, now, onChanged }: LeadPanelProps) {
  const { t, locale } = useOverviewFormat();
  const backends = useAppStore((s) => s.agentBackends);
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inFlight = useRef(false);

  const lead = overview.lead;
  const line = snapshot ? leadLine(snapshot, overviewLeadState(overview)) : overviewLeadState(overview);
  const sessionId = lead.chat_session_id ?? snapshot?.lead_session_id ?? null;
  const agent = agentLabel(lead.backend_id, lead.model, backends, "");
  const decisions = leadDecisions(overview, snapshot);

  const send = async (e: FormEvent) => {
    e.preventDefault();
    const content = text.trim();
    if (!content || inFlight.current) return;
    if (!sessionId) {
      setError(t("lead.no_session"));
      return;
    }
    inFlight.current = true;
    setSending(true);
    setError(null);
    try {
      await dispatchChatMessage({ sessionId, content });
      setText("");
    } catch (err) {
      setError(factoryErrorMessage(err));
    } finally {
      inFlight.current = false;
      setSending(false);
    }
  };

  return (
    <Panel
      title={t("lead.title")}
      titleId="overview-lead-title"
      glyph={<Icon name="chat" size={14} />}
      note={
        line && (
          <span className={styles.leadState} data-lead-state={line}>
            <AgentStatus state={leadAgentGlyph(line)} decorative />
            {t(`lead.state_${line}`)}
            {agent && ` · ${agent}`}
          </span>
        )
      }
    >
      {lead.stall && (
        <div className={styles.stallRow}>
          <div className={styles.stallLine} role="status">
            <Icon name="warning" size={14} />
            <span>{t("lead.stalled")}</span>
          </div>
          <StallControls
            factoryId={factoryId}
            stall={lead.stall}
            runId={lead.run_id}
            workspaceId={snapshot?.lead_workspace_id ?? null}
            sessionId={sessionId}
            onDone={onChanged}
          />
        </div>
      )}
      {decisions.length === 0 ? (
        <p className={styles.empty}>{t("lead.no_decisions")}</p>
      ) : (
        <ul className={styles.decisions} tabIndex={0} aria-label={t("lead.decisions_aria")}>
          {decisions.map((d) => (
            <li key={d.event_id} className={styles.decision} data-decision-seq={d.seq ?? undefined}>
              <span className={`${styles.mono} ${styles.dim} ${styles.decisionSeq}`}>
                {d.seq != null ? t("lead.decision_no", { seq: d.seq }) : ""}
              </span>
              <div className={styles.decisionBody}>
                <div className={styles.decisionText}>{d.text}</div>
                {d.reason && <p className={styles.decisionReason}>{t("lead.decision_reason", { reason: d.reason })}</p>}
              </div>
              <span className={`${styles.mono} ${styles.faint} ${styles.decisionAge}`}>
                {formatAge(d.created_at, now, locale) ?? ""}
              </span>
            </li>
          ))}
        </ul>
      )}
      <form className={styles.ask} onSubmit={(e) => void send(e)}>
        <Icon name="chat" size={14} />
        <input
          className={styles.askInput}
          value={text}
          onChange={(e) => setText(e.target.value)}
          placeholder={t("lead.ask_placeholder")}
          aria-label={t("lead.ask_aria")}
          disabled={sending}
        />
        <span className={`${styles.mono} ${styles.faint}`} aria-hidden="true">
          ↵
        </span>
      </form>
      {line === "held" && <p className={styles.hint}>{t("lead.held_hint")}</p>}
      {error && (
        <p className={styles.errorText} role="alert">
          {error}
        </p>
      )}
    </Panel>
  );
}
