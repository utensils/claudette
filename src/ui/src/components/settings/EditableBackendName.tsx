import { useState } from "react";
import { useTranslation } from "react-i18next";
import styles from "./EditableBackendName.module.css";

/**
 * A backend's display name that can be renamed in place. It reads as plain
 * text where it sits (the selected endpoint tab); hovering or focusing it
 * highlights it, and clicking turns it into an input. Enter or blur commits,
 * Escape cancels. An emptied name commits `fallback`, which the backend
 * treats as "use the automatic name".
 */
export function EditableBackendName({
  label,
  display,
  fallback,
  className,
  onCommit,
}: {
  label: string;
  /** Text shown at rest when it differs from the name being edited, such
   *  as a name numbered to tell two endpoints apart. Defaults to `label`. */
  display?: string;
  fallback: string;
  className?: string;
  onCommit: (name: string) => void;
}) {
  const { t } = useTranslation("settings");
  const [draft, setDraft] = useState<string | null>(null);

  if (draft === null) {
    return (
      <button
        type="button"
        className={`${styles.title}${className ? ` ${className}` : ""}`}
        title={t("models_backend_rename")}
        aria-label={`${label}: ${t("models_backend_rename")}`}
        onClick={() => setDraft(label)}
      >
        {display ?? label}
      </button>
    );
  }

  const commit = () => {
    const name = draft.trim() || fallback;
    setDraft(null);
    if (name !== label) onCommit(name);
  };

  return (
    <input
      className={`${styles.input}${className ? ` ${className}` : ""}`}
      value={draft}
      autoFocus
      aria-label={t("models_backend_rename")}
      onFocus={(e) => e.currentTarget.select()}
      onChange={(e) => setDraft(e.target.value)}
      onBlur={commit}
      onKeyDown={(e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          commit();
        } else if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          setDraft(null);
        }
      }}
    />
  );
}
