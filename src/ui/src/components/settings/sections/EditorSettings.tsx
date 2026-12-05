import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import { setAppSetting } from "../../../services/tauri";
import { SettingRow, SettingToggle } from "../SettingRow";
import { defaultBool, isKeyModified } from "../registry";
import styles from "../Settings.module.css";

type GutterBase = "head" | "merge_base";

export function EditorSettings() {
  const { t } = useTranslation("settings");
  const editorGitGutterBase = useAppStore((s) => s.editorGitGutterBase);
  const setEditorGitGutterBase = useAppStore((s) => s.setEditorGitGutterBase);
  const minimapEnabled = useAppStore((s) => s.editorMinimapEnabled);
  const setMinimapEnabled = useAppStore((s) => s.setEditorMinimapEnabled);
  const revealActiveFileInTree = useAppStore((s) => s.revealActiveFileInTree);
  const setRevealActiveFileInTree = useAppStore(
    (s) => s.setRevealActiveFileInTree,
  );
  const [error, setError] = useState<string | null>(null);
  // Lock controls while a persistence write is in flight. Without this,
  // a rapid sequence whose writes reject in interleaved order would have
  // a later catch roll the store back to a stale value even though the
  // persisted value never went there — the UI would then disagree with
  // disk until the app is restarted. Shared across the radios and the
  // minimap toggle so concurrent writes can't race each other either.
  const [pending, setPending] = useState(false);

  const handleChange = async (value: GutterBase) => {
    if (pending) return;
    const previous = editorGitGutterBase;
    setEditorGitGutterBase(value);
    setPending(true);
    try {
      setError(null);
      await setAppSetting("editor_git_gutter_base", value);
    } catch (e) {
      setEditorGitGutterBase(previous);
      setError(String(e));
    } finally {
      setPending(false);
    }
  };

  const handleMinimapToggle = async () => {
    if (pending) return;
    const next = !minimapEnabled;
    setMinimapEnabled(next);
    setPending(true);
    try {
      setError(null);
      await setAppSetting("editor_minimap_enabled", next ? "true" : "false");
    } catch (e) {
      setMinimapEnabled(!next);
      setError(String(e));
    } finally {
      setPending(false);
    }
  };

  const handleRevealActiveFileToggle = async () => {
    if (pending) return;
    const next = !revealActiveFileInTree;
    setRevealActiveFileInTree(next);
    setPending(true);
    try {
      setError(null);
      await setAppSetting(
        "editor_reveal_active_file_in_tree",
        next ? "true" : "false",
      );
    } catch (e) {
      setRevealActiveFileInTree(!next);
      setError(String(e));
    } finally {
      setPending(false);
    }
  };

  return (
    <div>
      <h2 className={styles.sectionTitle}>{t("editor_title")}</h2>

      {error && <div className={styles.error}>{error}</div>}

      <SettingRow
        id="editor-gutter-base"
        stacked
        label={t("editor_gutter_base_label")}
        description={t("editor_gutter_base_desc")}
        modified={isKeyModified("editor_git_gutter_base", editorGitGutterBase)}
        onReset={() => void handleChange("head")}
      >
        <label className={styles.radioLabel}>
          <input
            type="radio"
            name="editor-gutter-base"
            checked={editorGitGutterBase === "head"}
            disabled={pending}
            onChange={() => handleChange("head")}
          />
          <div>
            <div>{t("editor_gutter_base_head")}</div>
            <div className={styles.fieldHint}>
              {t("editor_gutter_base_head_desc")}
            </div>
          </div>
        </label>

        <label className={styles.radioLabel}>
          <input
            type="radio"
            name="editor-gutter-base"
            checked={editorGitGutterBase === "merge_base"}
            disabled={pending}
            onChange={() => handleChange("merge_base")}
          />
          <div>
            <div>{t("editor_gutter_base_merge_base")}</div>
            <div className={styles.fieldHint}>
              {t("editor_gutter_base_merge_base_desc")}
            </div>
          </div>
        </label>
      </SettingRow>

      <SettingRow
        id="editor-minimap"
        label={t("editor_minimap_label")}
        description={t("editor_minimap_desc")}
        modified={isKeyModified("editor_minimap_enabled", String(minimapEnabled))}
        onReset={() => {
          if (minimapEnabled !== defaultBool("editor_minimap_enabled")) void handleMinimapToggle();
        }}
      >
        <SettingToggle
          checked={minimapEnabled}
          label={t("editor_minimap_label")}
          disabled={pending}
          onChange={() => void handleMinimapToggle()}
        />
      </SettingRow>

      <SettingRow
        id="editor-reveal-active-file"
        label={t("editor_reveal_active_file_label")}
        description={t("editor_reveal_active_file_desc")}
        modified={isKeyModified("editor_reveal_active_file_in_tree", String(revealActiveFileInTree))}
        onReset={() => {
          if (revealActiveFileInTree !== defaultBool("editor_reveal_active_file_in_tree")) {
            void handleRevealActiveFileToggle();
          }
        }}
      >
        <SettingToggle
          checked={revealActiveFileInTree}
          label={t("editor_reveal_active_file_label")}
          disabled={pending}
          onChange={() => void handleRevealActiveFileToggle()}
        />
      </SettingRow>
    </div>
  );
}
