import { useRef, useState } from "react";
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
  defaults: { title: string; base: string };
  onClose: () => void;
  /** Resolves to the host's error text, or `null` when a pull request is shown. */
  onSubmit: (draft: PullRequestDraft) => Promise<string | null>;
}

/** Title, description, base branch and draft. The host refuses what cannot be opened and says why; its words are shown as sent. */
export function PullRequestSheet({ open, defaults, onClose, onSubmit }: PullRequestSheetProps) {
  const { t } = useTranslation("changes");
  const [title, setTitle] = useState(defaults.title);
  const [body, setBody] = useState("");
  const [base, setBase] = useState(defaults.base);
  const [draft, setDraft] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const sending = useRef(false);

  const submit = async () => {
    if (sending.current) return;
    sending.current = true;
    setBusy(true);
    setFailure(null);
    const failed = await onSubmit({ title: title.trim(), body, base: base.trim(), draft });
    sending.current = false;
    setBusy(false);
    setFailure(failed);
  };

  return (
    <BottomSheet open={open} onClose={onClose} label={t("pr_sheet")}>
      <h2 className={styles.sheetTitle}>{t("pr_title")}</h2>
      <div className={styles.form}>
        <TextInputRow label={t("pr_field_title")} value={title} onChange={setTitle} disabled={busy} />
        <TextArea label={t("pr_field_body")} value={body} onChange={setBody} placeholder={t("pr_body_placeholder")} disabled={busy} />
        <TextInputRow
          label={t("pr_field_base")}
          value={base}
          onChange={setBase}
          disabled={busy}
          autoCapitalize="off"
          autoCorrect="off"
          spellCheck={false}
        />
        <div className={styles.switchRow}>
          <span>{t("pr_draft")}</span>
          <Switch label={t("pr_draft")} checked={draft} onChange={setDraft} disabled={busy} />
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
          <PillButton label={t("cancel")} variant="ghost" onPress={onClose} />
          <PillButton
            label={t("pr_open")}
            variant="primary"
            icon="pull-request"
            disabled={busy || title.trim() === "" || base.trim() === ""}
            onPress={() => void submit()}
          />
        </PillRow>
      </div>
    </BottomSheet>
  );
}
