import { useId, useRef, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { Icon } from "../../ui";
import { updateDocumentMeta } from "../../../services/tauri/documents";
import { MAX_TAG_CHARS, addTag, removeTag } from "./reviewModel";
import styles from "./Review.module.css";

export interface TagEditorProps {
  documentId: string;
  /** The document's latest tags: every edit is built from these, never from
   *  a copy this component keeps. */
  tags: readonly string[];
  /** The core accepted the edit. */
  onUpdated: () => Promise<void>;
}

/** Add and remove tags through the core's update (it dedupes and limits;
 *  the checks here only explain a refusal before asking). One edit at a
 *  time: the controls are disabled while one is in flight. */
export function TagEditor({ documentId, tags, onUpdated }: TagEditorProps) {
  const { t } = useTranslation("documents");
  const inputId = useId();
  const [draft, setDraft] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  const busy = useRef(false);
  const inputRef = useRef<HTMLInputElement>(null);

  const save = async (next: string[]) => {
    if (busy.current) return false;
    busy.current = true;
    // The control that was used is about to be disabled or removed, which
    // would drop focus out of the panel.
    inputRef.current?.focus();
    setPending(true);
    setError(null);
    try {
      await updateDocumentMeta(documentId, { tags: next });
      // Stay disabled until the reload lands: a second edit built from the
      // old list could bring back a tag that was just removed.
      await onUpdated();
      return true;
    } catch (err) {
      setError(t("review.tag_failed", { message: err instanceof Error ? err.message : String(err) }));
      return false;
    } finally {
      busy.current = false;
      setPending(false);
    }
  };

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const result = addTag(tags, draft);
    if (!result.ok) {
      if (result.reason === "exists") setError(t("review.tag_exists", { tag: result.tag }));
      else if (result.reason === "too_long") setError(t("review.tag_too_long", { max: MAX_TAG_CHARS }));
      return;
    }
    if (await save(result.tags)) setDraft("");
  };

  return (
    <div className={styles.tags}>
      {tags.length === 0 ? (
        <span className={styles.dim}>{t("review.tags_none")}</span>
      ) : (
        <ul className={styles.tagList}>
          {tags.map((tag) => (
            <li key={tag} className={styles.tag}>
              <span>{tag}</span>
              <button
                type="button"
                className={styles.tagRemove}
                disabled={pending}
                aria-label={t("review.tag_remove", { tag })}
                onClick={() => void save(removeTag(tags, tag))}
              >
                <Icon name="close" size={12} />
              </button>
            </li>
          ))}
        </ul>
      )}
      <form className={styles.tagForm} onSubmit={(e) => void submit(e)}>
        <label htmlFor={inputId} className={styles.srOnly}>
          {t("review.tag_add_label")}
        </label>
        <input
          ref={inputRef}
          id={inputId}
          className={styles.tagInput}
          value={draft}
          // Not `disabled`: that would drop focus.
          readOnly={pending}
          placeholder={t("review.tag_add_placeholder")}
          onChange={(e) => {
            setDraft(e.target.value);
            setError(null);
          }}
        />
        <button type="submit" className={styles.tagAdd} disabled={pending || draft.trim() === ""}>
          {t("review.tag_add")}
        </button>
      </form>
      {error !== null && (
        <p className={styles.error} role="alert">
          {error}
        </p>
      )}
    </div>
  );
}
