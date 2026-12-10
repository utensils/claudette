import { useTranslation } from "react-i18next";
import { BottomSheet, Chip, PillButton, PillRow, Switch, TextInputRow } from "../../design";
import { TextArea } from "../../components/TextArea";
import styles from "./Changes.module.css";

export interface PullRequestDraft {
  title: string;
  body: string;
  base: string;
  draft: boolean;
}

export interface PullRequestSheetProps {
  open: boolean;
  /** What is in the fields. The screen keeps it, so closing and reopening the sheet does not lose it. */
  draft: PullRequestDraft;
  onDraft: (draft: PullRequestDraft) => void;
  /** A request is in flight: the fields, Cancel and the scrim are locked. */
  busy: boolean;
  /** The host's error text from the last request, kept across close and reopen. */
  failure: string | null;
  onClose: () => void;
  onSubmit: () => void;
}

/** Title, description, base branch and draft. The host refuses what cannot be opened and says why; its words are shown as sent. */
export function PullRequestSheet({ open, draft, onDraft, busy, failure, onClose, onSubmit }: PullRequestSheetProps) {
  const { t } = useTranslation("changes");
  const set = (patch: Partial<PullRequestDraft>) => onDraft({ ...draft, ...patch });
  const close = () => {
    if (!busy) onClose();
  };

  return (
    <BottomSheet open={open} onClose={close} label={t("pr_sheet")}>
      <h2 className={styles.sheetTitle}>{t("pr_title")}</h2>
      <div className={styles.form}>
        <span className={styles.fieldLabel} aria-hidden="true">{t("pr_field_title")}</span>
        <TextInputRow label={t("pr_field_title")} value={draft.title} onChange={(title) => set({ title })} disabled={busy} />
        <span className={styles.fieldLabel} aria-hidden="true">{t("pr_field_body")}</span>
        <TextArea label={t("pr_field_body")} value={draft.body} onChange={(body) => set({ body })} placeholder={t("pr_body_placeholder")} disabled={busy} />
        <span className={styles.fieldLabel} aria-hidden="true">{t("pr_field_base")}</span>
        <TextInputRow
          label={t("pr_field_base")}
          value={draft.base}
          onChange={(base) => set({ base })}
          disabled={busy}
          autoCapitalize="off"
          autoCorrect="off"
          spellCheck={false}
        />
        <div className={styles.switchRow}>
          <span>{t("pr_draft")}</span>
          <Switch label={t("pr_draft")} checked={draft.draft} onChange={(v) => set({ draft: v })} disabled={busy} />
        </div>
        {failure ? (
          <div role="alert" className={styles.alert}>
            <Chip variant="bad" icon="warning">
              {t("pr_failed")}
            </Chip>
            <span>{failure}</span>
          </div>
        ) : null}
        <PillRow>
          <PillButton label={t("cancel")} variant="ghost" disabled={busy} onPress={close} />
          <PillButton
            label={t("pr_open")}
            variant="primary"
            icon="pull-request"
            disabled={busy || draft.title.trim() === "" || draft.base.trim() === ""}
            onPress={onSubmit}
          />
        </PillRow>
      </div>
    </BottomSheet>
  );
}
