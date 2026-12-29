import { useId, useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { AgentStatus, Button, Icon, type IconName } from "../../ui";
import { useAppStore } from "../../../stores/useAppStore";
import type { ToolActivity } from "../../../stores/useAppStore";
import { formatBytes } from "../../../utils/formatBytes";
import { HighlightedPlainText } from "../HighlightedPlainText";
import { CardThumbnail } from "./CardThumbnail";
import { AllowHostButton } from "./AllowHostButton";
import { docCardModel, findConflictRetry, type DocCardModel } from "./docCardModel";
import type { DocWarning } from "./docToolCall";
import {
  openDocumentBesideChat,
  openDocumentHistory,
  stopSessionTurn,
} from "./docCardActions";
import { useDocumentRecord } from "./useDocumentRecord";
import styles from "./DocumentToolCard.module.css";

export interface DocumentToolCardProps {
  activity: ToolActivity;
  /** The chat session the activity belongs to: Stop and the conflict's
   *  retry lookup act on this session only. */
  sessionId?: string;
  searchQuery: string;
  /** The activity belongs to the running turn. */
  live?: boolean;
}

/**
 * A `doc_create`, `doc_edit` or `doc_replace` call in the transcript: a card
 * for each state (writing, published, revision, blocked host, conflict)
 * instead of the tool's HTML. Every string on it comes from the agent and is
 * rendered as text.
 */
export function DocumentToolCard({ activity, sessionId, searchQuery, live = false }: DocumentToolCardProps) {
  const model = useMemo(
    () => docCardModel(activity, live),
    // eslint-disable-next-line react-hooks/exhaustive-deps -- keyed on the fields it reads
    [activity.toolName, activity.inputJson, activity.resultText, live],
  );
  if (!model) return null;
  return (
    <div className={styles.cardWrap} data-testid="document-card" data-state={model.kind}>
      <CardBody model={model} activity={activity} sessionId={sessionId} searchQuery={searchQuery} />
    </div>
  );
}

function CardBody({
  model,
  activity,
  sessionId,
  searchQuery,
}: {
  model: DocCardModel;
  activity: ToolActivity;
  sessionId?: string;
  searchQuery: string;
}) {
  switch (model.kind) {
    case "writing":
      return <WritingCard model={model} sessionId={sessionId} />;
    case "failed":
      return <QuietCard model={model} />;
    case "published":
      return <PublishedCard model={model} searchQuery={searchQuery} />;
    case "revision":
      return <RevisionCard model={model} searchQuery={searchQuery} />;
    case "conflict":
      return <ConflictCard model={model} activity={activity} sessionId={sessionId} />;
  }
}

function Title({ text, searchQuery }: { text: string | null; searchQuery: string }) {
  const { t } = useTranslation("documents");
  return (
    <span className={styles.title}>
      <HighlightedPlainText text={text || t("chat.untitled")} query={searchQuery} />
    </span>
  );
}

function Header({ icon, warn, children }: { icon: IconName; warn?: boolean; children: ReactNode }) {
  return (
    <div className={styles.header}>
      <Icon
        name={icon}
        size={14}
        aria-hidden="true"
        className={warn ? styles.iconWarn : styles.icon}
      />
      {children}
    </div>
  );
}

function WritingCard({
  model,
  sessionId,
}: {
  model: Extract<DocCardModel, { kind: "writing" }>;
  sessionId?: string;
}) {
  const { t } = useTranslation("documents");
  const lookup = useDocumentRecord(model.title ? null : model.documentId);
  const [stopping, setStopping] = useState(false);
  const title = model.title ?? (lookup.state === "found" ? lookup.record.title : null);
  return (
    <div className={`${styles.card} ${styles.writing}`}>
      <span className={styles.writingThumb} aria-hidden="true" />
      <div className={styles.body}>
        <div className={styles.header}>
          <span className={styles.heading}>{t("chat.writing")}</span>
          <AgentStatus state="running" />
        </div>
        <div className={styles.meta}>
          {title && <span className={styles.metaTitle}>{title}</span>}
          {model.streamedBytes !== null && (
            <span>{t("chat.bytes_so_far", { size: formatBytes(model.streamedBytes) })}</span>
          )}
        </div>
      </div>
      {sessionId && (
        <Button
          size="sm"
          icon={<Icon name="stop" size={14} />}
          disabled={stopping}
          aria-label={t("chat.stop_aria")}
          onClick={() => {
            setStopping(true);
            void stopSessionTurn(sessionId).catch((err: unknown) => {
              console.error("document card stop failed:", err);
              setStopping(false);
            });
          }}
        >
          {t("chat.stop")}
        </Button>
      )}
    </div>
  );
}

function QuietCard({
  model,
}: {
  model: Extract<DocCardModel, { kind: "failed" }>;
}) {
  const { t } = useTranslation("documents");
  const lookup = useDocumentRecord(model.title ? null : model.documentId);
  const title = model.title ?? (lookup.state === "found" ? lookup.record.title : null);
  return (
    <div className={`${styles.card} ${styles.quiet}`}>
      <div className={styles.body}>
        <Header icon="docs">
          <span className={styles.heading}>{t("chat.not_saved")}</span>
          {title && <span className={styles.metaTitle}>{title}</span>}
        </Header>
        {model.message && (
          <div className={styles.detail}>{model.message}</div>
        )}
      </div>
    </div>
  );
}

function Unavailable({ title, searchQuery }: { title: string | null; searchQuery: string }) {
  const { t } = useTranslation("documents");
  return (
    <div className={`${styles.card} ${styles.quiet}`}>
      <div className={styles.body}>
        <Header icon="docs">
          <Title text={title} searchQuery={searchQuery} />
        </Header>
        <div className={styles.detail}>{t("chat.unavailable")}</div>
      </div>
    </div>
  );
}

function PublishedCard({
  model,
  searchQuery,
}: {
  model: Extract<DocCardModel, { kind: "published" }>;
  searchQuery: string;
}) {
  const { t } = useTranslation("documents");
  const lookup = useDocumentRecord(model.documentId);
  if (!model.documentId || lookup.state === "missing") {
    return <Unavailable title={model.title} searchQuery={searchQuery} />;
  }
  const documentId = model.documentId;
  const warned = model.warnings.length > 0;
  return (
    <div className={`${styles.card} ${styles.published}`}>
      <CardThumbnail documentId={documentId} version={model.version} />
      <div className={styles.body}>
        <Header icon={warned ? "warning" : "docs"} warn={warned}>
          <Title text={model.title} searchQuery={searchQuery} />
          {model.version !== null && (
            <span className={styles.chip}>{t("chat.version", { version: model.version })}</span>
          )}
        </Header>
        {model.description && (
          <div className={styles.detail}>
            <HighlightedPlainText text={model.description} query={searchQuery} />
          </div>
        )}
        <div className={styles.meta}>
          {model.byteSize !== null && <span>{formatBytes(model.byteSize)}</span>}
          {model.libraries.map((name) => (
            <span key={name}>{name}</span>
          ))}
        </div>
        <Warnings warnings={model.warnings} />
        <CheckNotes notes={model.notes} />
        <div className={styles.actions}>
          <Button size="sm" onClick={() => openDocumentBesideChat(documentId, model.version)}>
            {warned ? t("chat.open_anyway") : t("chat.open")}
          </Button>
          {warned && <WarningHostButtons warnings={model.warnings} />}
          <Button size="sm" onClick={() => openDocumentHistory(documentId, model.version)}>
            {t("chat.versions")}
          </Button>
        </div>
      </div>
    </div>
  );
}

function RevisionCard({
  model,
  searchQuery,
}: {
  model: Extract<DocCardModel, { kind: "revision" }>;
  searchQuery: string;
}) {
  const { t } = useTranslation("documents");
  const lookup = useDocumentRecord(model.documentId);
  if (!model.documentId || lookup.state === "missing") {
    return <Unavailable title={model.title} searchQuery={searchQuery} />;
  }
  const documentId = model.documentId;
  const warned = model.warnings.length > 0;
  return (
    <div className={`${styles.card} ${styles.revision}`}>
      <div className={styles.body}>
        <Header icon={warned ? "warning" : "file-edit"} warn={warned}>
          <Title text={model.title} searchQuery={searchQuery} />
          {model.fromVersion !== null && model.version !== null && (
            <span className={styles.chip}>
              {t("chat.version_range", { from: model.fromVersion, to: model.version })}
            </span>
          )}
          {model.added !== null && model.removed !== null && (
            <span
              className={styles.churn}
              aria-label={t("chat.churn_aria", { added: model.added, removed: model.removed })}
            >
              <span className={styles.added}>+{model.added}</span>{" "}
              <span className={styles.removed}>{"−"}{model.removed}</span>
            </span>
          )}
        </Header>
        {model.changeSummary && (
          <div className={styles.detail}>
            <HighlightedPlainText text={model.changeSummary} query={searchQuery} />
          </div>
        )}
        <Warnings warnings={model.warnings} />
        <CheckNotes notes={model.notes} />
        <div className={styles.actions}>
          <Button size="sm" onClick={() => openDocumentBesideChat(documentId, model.version)}>
            {warned
              ? t("chat.open_anyway")
              : model.version !== null
                ? t("chat.open_version", { version: model.version })
                : t("chat.open")}
          </Button>
          {warned && <WarningHostButtons warnings={model.warnings} />}
          {model.fromVersion !== null && model.version !== null && (
            <Button
              size="sm"
              onClick={() => openDocumentHistory(documentId, model.version, model.fromVersion)}
            >
              {t("chat.compare")}
            </Button>
          )}
        </div>
      </div>
    </div>
  );
}

const EMPTY: readonly ToolActivity[] = [];

function ConflictCard({
  model,
  activity,
  sessionId,
}: {
  model: Extract<DocCardModel, { kind: "conflict" }>;
  activity: ToolActivity;
  sessionId?: string;
}) {
  const { t } = useTranslation("documents");
  const lookup = useDocumentRecord(model.documentId);
  const completed = useAppStore((s) => (sessionId ? s.completedTurns[sessionId] : undefined));
  const running = useAppStore((s) => (sessionId ? s.toolActivities[sessionId] : undefined));
  const documentId = model.documentId;
  const retry = useMemo(() => {
    if (!documentId) return null;
    const all = [...(completed ?? []).flatMap((turn) => turn.activities), ...(running ?? EMPTY)];
    return findConflictRetry(all, activity.toolUseId, documentId);
  }, [completed, running, activity.toolUseId, documentId]);

  const title = lookup.state === "found" ? lookup.record.title : null;
  if (!documentId || lookup.state === "missing") {
    return <Unavailable title={title} searchQuery="" />;
  }
  return (
    <div className={`${styles.card} ${styles.conflict}`}>
      <div className={styles.body}>
        <Header icon="history">
          <Title text={title} searchQuery="" />
          {model.staleVersion !== null && (
            <span className={`${styles.chip} ${styles.chipWarn}`}>
              {t("chat.conflict_stale", { version: model.staleVersion })}
            </span>
          )}
        </Header>
        <div className={styles.detail}>
          {retry
            ? t("chat.conflict_retried", { from: retry.from, to: retry.to })
            : model.currentVersion !== null
              ? t("chat.conflict_body", { version: model.currentVersion })
              : t("chat.conflict_body_unknown")}
        </div>
        {retry && (
          <div className={styles.actions}>
            <Button size="sm" onClick={() => openDocumentHistory(documentId, retry.to, retry.from)}>
              {t("chat.compare_range", { from: retry.from, to: retry.to })}
            </Button>
          </div>
        )}
      </div>
    </div>
  );
}

/** At most this many warnings, and Allow host buttons, on one card. */
export const MAX_SHOWN_WARNINGS = 5;

function Warnings({ warnings }: { warnings: DocWarning[] }) {
  const { t } = useTranslation("documents");
  if (warnings.length === 0) return null;
  const shown = warnings.slice(0, MAX_SHOWN_WARNINGS);
  const more = warnings.length - shown.length;
  return (
    <ul className={styles.warnings}>
      {shown.map((warning, index) => (
        <li key={`${warning.code}:${index}`} className={styles.warning}>
          {warning.message}
        </li>
      ))}
      {more > 0 && <li className={styles.warning}>{t("chat.more_warnings", { count: more })}</li>}
    </ul>
  );
}

/** The publish checks' notes (D28): a quiet count that expands to the
 *  messages. Never the blocked state, so the card keeps its plain Open. */
function CheckNotes({ notes }: { notes: DocWarning[] }) {
  const { t } = useTranslation("documents");
  const [open, setOpen] = useState(false);
  const id = useId();
  if (notes.length === 0) return null;
  const shown = notes.slice(0, MAX_SHOWN_WARNINGS);
  const more = notes.length - shown.length;
  return (
    <div className={styles.notes}>
      <button
        type="button"
        className={styles.notesToggle}
        aria-expanded={open}
        aria-controls={id}
        onClick={() => setOpen((v) => !v)}
        data-testid="document-card-notes"
      >
        {t("lifecycle.notes", { count: notes.length })}
      </button>
      {open && (
        <ul id={id} className={styles.warnings}>
          {shown.map((note, index) => (
            <li key={`${note.code}:${index}`} className={styles.warning}>
              {note.message}
            </li>
          ))}
          {more > 0 && <li className={styles.warning}>{t("chat.more_warnings", { count: more })}</li>}
        </ul>
      )}
    </div>
  );
}

/** One "Allow host" per distinct host the warnings name, up to the cap. */
function WarningHostButtons({ warnings }: { warnings: DocWarning[] }) {
  const { t } = useTranslation("documents");
  const hosts = [...new Set(warnings.map((w) => w.host).filter((h): h is string => !!h))];
  const shown = hosts.slice(0, MAX_SHOWN_WARNINGS);
  const more = hosts.length - shown.length;
  return (
    <>
      {shown.map((host) => (
        <AllowHostButton key={host} host={host} named={hosts.length > 1} />
      ))}
      {more > 0 && <span className={styles.inlineNote}>{t("chat.more_hosts", { count: more })}</span>}
    </>
  );
}
