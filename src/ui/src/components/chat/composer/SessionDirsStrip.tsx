import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import { Icon } from "../../ui";
import { useAppStore } from "../../../stores/useAppStore";
import { removeSessionAdditionalDir } from "../../../services/tauri/sessionDirs";
import { formatShortDirName } from "../addDirCommand";
import styles from "./SessionDirsStrip.module.css";

interface SessionDirsStripProps {
  sessionId: string;
}

/**
 * Compact strip of removable chips showing directories added to the active
 * session via `/add-dir` or `@add-dir`. Renders nothing when no extra
 * directories are attached.
 */
export function SessionDirsStrip({ sessionId }: SessionDirsStripProps) {
  const { t } = useTranslation("chat");
  const dirs = useAppStore((s) => s.sessionAdditionalDirs[sessionId]);
  const loadSessionAdditionalDirs = useAppStore(
    (s) => s.loadSessionAdditionalDirs,
  );
  const setSessionAdditionalDirs = useAppStore(
    (s) => s.setSessionAdditionalDirs,
  );

  useEffect(() => {
    void loadSessionAdditionalDirs(sessionId);
  }, [sessionId, loadSessionAdditionalDirs]);

  if (!dirs || dirs.length === 0) return null;

  const handleRemove = async (dir: string) => {
    try {
      const res = await removeSessionAdditionalDir(sessionId, dir);
      setSessionAdditionalDirs(sessionId, res.dirs);
    } catch (err) {
      console.error("Failed to remove session directory:", err);
    }
  };

  return (
    <div
      className={styles.strip}
      role="list"
      aria-label={t("session_dir_strip_label")}
    >
      {dirs.map((dir) => (
        <div key={dir} className={styles.chip} role="listitem" title={dir}>
          <span className={styles.icon} aria-hidden="true">
            <Icon name="folder" size={14} />
          </span>
          <span className={styles.path}>{formatShortDirName(dir)}</span>
          <button
            type="button"
            className={styles.removeBtn}
            onClick={() => void handleRemove(dir)}
            aria-label={t("session_dir_remove_aria", { path: dir })}
            title={t("session_dir_remove_aria", { path: dir })}
          >
            <Icon name="close" size={14} />
          </button>
        </div>
      ))}
    </div>
  );
}
