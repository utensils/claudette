import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { BottomSheet, Chip, PillButton, PillRow } from "../../design";
import { TextArea } from "../../components/TextArea";
import styles from "./Changes.module.css";

export interface CommentSheetProps {
  open: boolean;
  /** `path` and the hunk's lines, so the sheet says what the comment is about. */
  about: string;
  onClose: () => void;
  /** Resolves to the failure text, or `null` when it was sent. */
  onSend: (comment: string) => Promise<string | null>;
}

/** Comment on the hunk on screen: what is typed is sent to the chat with the hunk quoted. */
export function CommentSheet({ open, about, onClose, onSend }: CommentSheetProps) {
  const { t } = useTranslation("changes");
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const sending = useRef(false);

  const send = async () => {
    if (sending.current || text.trim() === "") return;
    sending.current = true;
    setBusy(true);
    setFailure(null);
    const failed = await onSend(text);
    sending.current = false;
    setBusy(false);
    if (failed === null) setText("");
    else setFailure(failed);
  };

  return (
    <BottomSheet open={open} onClose={onClose} label={t("comment_sheet")}>
      <h2 className={styles.sheetTitle}>{t("comment_title")}</h2>
      <div className={styles.form}>
        <p className={styles.note}>{about}</p>
        <TextArea label={t("comment_field")} value={text} onChange={setText} placeholder={t("comment_placeholder")} disabled={busy} />
        <p className={styles.note}>{t("comment_hint")}</p>
        {failure ? (
          <div role="alert" className={styles.alert}>
            <Chip variant="bad" icon="warning">
              {t("comment_failed")}
            </Chip>
            <span>{failure}</span>
          </div>
        ) : null}
        <PillRow>
          <PillButton label={t("cancel")} variant="ghost" onPress={onClose} />
          <PillButton label={t("comment_send")} variant="primary" icon="send" disabled={busy || text.trim() === ""} onPress={() => void send()} />
        </PillRow>
      </div>
    </BottomSheet>
  );
}
