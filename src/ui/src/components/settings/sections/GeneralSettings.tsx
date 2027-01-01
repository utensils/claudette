import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { getVersion } from "@tauri-apps/api/app";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import { getAppSetting, setAppSetting } from "../../../services/tauri";
import {
  applyUpdateChannel,
  checkForUpdate,
  installNow,
  installWhenIdle,
  waitsForSaving,
} from "../../../hooks/useAutoUpdater";
import i18n, { isSupportedLanguage } from "../../../i18n";
import { SettingGroup, SettingRow, SettingToggle } from "../SettingRow";
import { defaultBool, defaultOf, isKeyModified } from "../registry";
import styles from "../Settings.module.css";
import { Icon } from "../../ui";

type TrayIconStyle = "auto" | "light" | "dark" | "color";

export function GeneralSettings() {
  const { t } = useTranslation("settings");
  const { t: tCommon } = useTranslation("common");
  const worktreeBaseDir = useAppStore((s) => s.worktreeBaseDir);
  const setWorktreeBaseDir = useAppStore((s) => s.setWorktreeBaseDir);
  const fileDialogAvailable = useAppStore((s) => s.fileDialogAvailable);
  const browseAvailable = fileDialogAvailable !== false;
  const claudetteTerminalEnabled = useAppStore(
    (s) => s.claudetteTerminalEnabled,
  );
  const setClaudetteTerminalEnabled = useAppStore(
    (s) => s.setClaudetteTerminalEnabled,
  );
  const updateAvailable = useAppStore((s) => s.updateAvailable);
  const updateVersion = useAppStore((s) => s.updateVersion);
  const updateChannel = useAppStore((s) => s.updateChannel);
  const updateDownloading = useAppStore((s) => s.updateDownloading);
  const updateProgress = useAppStore((s) => s.updateProgress);
  const updateInstallWhenIdle = useAppStore((s) => s.updateInstallWhenIdle);
  const updateWaitsForSave = useAppStore(waitsForSaving);
  const openModal = useAppStore((s) => s.openModal);

  // While an install is in flight (downloading, or queued to install when
  // agents go idle), changing the channel would silently swap the endpoint
  // for an update that's already on its way. Lock the dropdown until that
  // resolves (the app restarts after install, so this is short-lived).
  const channelLocked = updateDownloading || updateInstallWhenIdle;

  const [path, setPath] = useState(worktreeBaseDir);
  const [trayEnabled, setTrayEnabled] = useState(defaultBool("tray_enabled"));
  const [trayIconStyle, setTrayIconStyle] = useState<TrayIconStyle>(
    defaultOf("tray_icon_style") as TrayIconStyle,
  );
  const [archiveOnMerge, setArchiveOnMerge] = useState(defaultBool("archive_on_merge"));
  const [language, setLanguageState] = useState(defaultOf("language"));
  const [error, setError] = useState<string | null>(null);
  const [appVersion, setAppVersion] = useState("");
  const [checkState, setCheckState] = useState<"idle" | "checking" | "up-to-date">("idle");

  useEffect(() => {
    setPath(worktreeBaseDir);
  }, [worktreeBaseDir]);

  useEffect(() => {
    getAppSetting("tray_enabled")
      .then((val) => setTrayEnabled(val !== "false"))
      .catch(() => {});
    getAppSetting("tray_icon_style")
      .then((val) => {
        if (val === "light" || val === "dark" || val === "color") {
          setTrayIconStyle(val);
        } else {
          setTrayIconStyle(defaultOf("tray_icon_style") as TrayIconStyle);
        }
      })
      .catch(() => {});
    getAppSetting("archive_on_merge")
      .then((val) => setArchiveOnMerge(val === "true"))
      .catch(() => {});
    getAppSetting("language")
      .then((val) => { if (val && isSupportedLanguage(val)) setLanguageState(val); })
      .catch(() => {});
  }, []);

  useEffect(() => {
    getVersion().then(setAppVersion).catch(() => {});
  }, []);

  // Auto-reset "up to date" message after 4 seconds.
  useEffect(() => {
    if (checkState !== "up-to-date") return;
    const timer = setTimeout(() => setCheckState("idle"), 4000);
    return () => clearTimeout(timer);
  }, [checkState]);

  // If an update becomes available (e.g. from the banner), reset to idle.
  useEffect(() => {
    if (updateAvailable) setCheckState("idle");
  }, [updateAvailable]);

  const handleCheckForUpdates = async () => {
    setError(null);
    setCheckState("checking");
    const result = await checkForUpdate();
    if (result === "up-to-date") {
      setCheckState("up-to-date");
    } else if (result === "error") {
      setCheckState("idle");
      setError(t("general_update_check_failed"));
    } else {
      // "available" — the inline install controls below pick it up. Reset
      // the button so it doesn't stick on "Checking…". The fallback
      // useEffect on `updateAvailable` only fires on transitions, so it
      // can't recover when the auto-check has already cached the same
      // update.
      setCheckState("idle");
    }
  };

  const handlePathBlur = async () => {
    const trimmed = path.trim();
    if (trimmed && trimmed !== worktreeBaseDir) {
      try {
        setError(null);
        await setAppSetting("worktree_base_dir", trimmed);
        setWorktreeBaseDir(trimmed);
      } catch (e) {
        setError(String(e));
      }
    }
  };

  const handleTrayToggle = async () => {
    const next = !trayEnabled;
    setTrayEnabled(next);
    try {
      setError(null);
      await setAppSetting("tray_enabled", next ? "true" : "false");
    } catch (e) {
      setTrayEnabled(!next);
      setError(String(e));
    }
  };

  const handleClaudetteTerminalToggle = async () => {
    const next = !claudetteTerminalEnabled;
    setClaudetteTerminalEnabled(next);
    try {
      setError(null);
      await setAppSetting(
        "claudette_terminal_enabled",
        next ? "true" : "false",
      );
    } catch (e) {
      setClaudetteTerminalEnabled(!next);
      setError(String(e));
    }
  };

  const handleArchiveOnMergeToggle = async () => {
    const next = !archiveOnMerge;
    setArchiveOnMerge(next);
    try {
      setError(null);
      await setAppSetting("archive_on_merge", next ? "true" : "false");
    } catch (e) {
      setArchiveOnMerge(!next);
      setError(String(e));
    }
  };

  const handleTrayIconStyleChange = async (next: TrayIconStyle) => {
    const previous = trayIconStyle;
    setTrayIconStyle(next);
    try {
      setError(null);
      await setAppSetting("tray_icon_style", next);
    } catch (e) {
      setTrayIconStyle(previous);
      setError(String(e));
    }
  };

  const handleUpdateChannelChange = async (next: "stable" | "nightly") => {
    if (next === updateChannel) return;
    if (next === "nightly") {
      // Nightly opt-in is gated behind a confirmation modal; the modal owns
      // the persist + store update on confirm.
      openModal("confirmNightlyChannel");
      return;
    }
    try {
      setError(null);
      await applyUpdateChannel(next);
    } catch (e) {
      setError(String(e));
    }
  };

  const handleLanguageChange = async (next: string) => {
    const prev = language;
    setLanguageState(next);
    try {
      setError(null);
      await setAppSetting("language", next);
      await i18n.changeLanguage(next);
    } catch (e) {
      setLanguageState(prev);
      setError(String(e));
    }
  };

  return (
    <div>
      <h2 className={styles.sectionTitle}>{t("nav_general_updates")}</h2>

      {error && <div className={styles.error}>{error}</div>}

      <SettingGroup>
        <SettingRow
          label={t("general_app_version")}
          description={
            <>
              {appVersion ? `v${appVersion}` : "…"}
              {updateAvailable && updateVersion
                ? ` ${t("general_update_available_suffix", { version: updateVersion })}`
                : ""}
              {updateWaitsForSave ? <div>{tCommon("update_install_when_saved")}</div> : null}
            </>
          }
        >
          {updateDownloading ? (
            <button className={styles.iconBtn} disabled>
              {t("general_downloading", { progress: updateProgress })}
            </button>
          ) : updateAvailable && updateVersion ? (
            <div className={styles.inlineControl}>
              <button className={styles.iconBtn} onClick={installNow}>
                {t("general_install_now")}
              </button>
              {!updateInstallWhenIdle && (
                <button className={styles.iconBtn} onClick={installWhenIdle}>
                  {t("general_when_idle")}
                </button>
              )}
            </div>
          ) : (
            <button
              className={styles.iconBtn}
              onClick={handleCheckForUpdates}
              disabled={checkState === "checking"}
            >
              {checkState === "checking"
                ? t("general_checking")
                : checkState === "up-to-date"
                  ? t("general_up_to_date")
                  : t("general_check_updates")}
            </button>
          )}
        </SettingRow>

        <SettingRow
          id="update-channel"
          label={t("general_update_channel")}
          description={
            channelLocked ? t("general_channel_locked") : t("general_channel_nightly_hint")
          }
          modified={isKeyModified("update_channel", updateChannel)}
          onReset={channelLocked ? undefined : () => void handleUpdateChannelChange("stable")}
        >
          <select
            className={styles.select}
            value={updateChannel}
            aria-label={t("general_update_channel")}
            disabled={channelLocked}
            onChange={(e) => {
              const value = e.target.value;
              if (value === "stable" || value === "nightly") {
                handleUpdateChannelChange(value);
              }
            }}
          >
            <option value="stable">{t("general_channel_stable")}</option>
            <option value="nightly">{t("general_channel_nightly")}</option>
          </select>
        </SettingRow>

        <SettingRow id="worktree-base-dir" label={t("general_worktree_dir")} description={t("general_worktree_desc")}>
          <div className={styles.inlineControl}>
            <input
              className={styles.input}
              value={path}
              onChange={(e) => setPath(e.target.value)}
              onBlur={handlePathBlur}
              placeholder={t("general_worktree_placeholder")}
            />
            {browseAvailable && (
              <button
                className={styles.iconBtn}
                onClick={async () => {
                  try {
                    const selected = await open({ directory: true, multiple: false });
                    if (selected) {
                      setPath(selected);
                      setError(null);
                      await setAppSetting("worktree_base_dir", selected);
                      setWorktreeBaseDir(selected);
                    }
                  } catch (e) {
                    setError(String(e));
                  }
                }}
                title={tCommon("browse")}
              >
                <Icon name="folder-open" size={14} />
              </button>
            )}
          </div>
          {!browseAvailable && (
            <div className={styles.fieldHint}>{tCommon("file_picker_unavailable")}</div>
          )}
        </SettingRow>
      </SettingGroup>

      <SettingGroup>
        <SettingRow
          id="archive-on-merge"
          label={t("general_archive_on_merge")}
          description={t("general_archive_on_merge_desc")}
          modified={isKeyModified("archive_on_merge", String(archiveOnMerge))}
          onReset={() => {
            if (archiveOnMerge !== defaultBool("archive_on_merge")) void handleArchiveOnMergeToggle();
          }}
        >
          <SettingToggle
            checked={archiveOnMerge}
            label={t("general_archive_on_merge")}
            onChange={() => void handleArchiveOnMergeToggle()}
          />
        </SettingRow>

        <SettingRow
          id="claudette-terminal"
          label={t("general_claudette_terminal")}
          description={t("general_claudette_terminal_desc")}
          modified={isKeyModified("claudette_terminal_enabled", String(claudetteTerminalEnabled))}
          onReset={() => {
            if (claudetteTerminalEnabled !== defaultBool("claudette_terminal_enabled")) {
              void handleClaudetteTerminalToggle();
            }
          }}
        >
          <SettingToggle
            checked={claudetteTerminalEnabled}
            label={t("general_claudette_terminal")}
            onChange={() => void handleClaudetteTerminalToggle()}
          />
        </SettingRow>

        <SettingRow
          id="system-tray"
          label={t("general_system_tray")}
          description={t("general_system_tray_desc")}
          modified={isKeyModified("tray_enabled", String(trayEnabled))}
          onReset={() => {
            if (trayEnabled !== defaultBool("tray_enabled")) void handleTrayToggle();
          }}
        >
          <SettingToggle
            checked={trayEnabled}
            label={t("general_system_tray")}
            onChange={() => void handleTrayToggle()}
          />
        </SettingRow>

        <SettingRow
          id="tray-icon-style"
          label={t("general_tray_icon_style")}
          description={t("general_tray_icon_style_desc")}
          modified={isKeyModified("tray_icon_style", trayIconStyle)}
          onReset={() => void handleTrayIconStyleChange(defaultOf("tray_icon_style") as TrayIconStyle)}
        >
          <select
            className={styles.select}
            value={trayIconStyle}
            aria-label={t("general_tray_icon_style")}
            disabled={!trayEnabled}
            onChange={(e) => {
              // The <select> options below only emit these four values,
              // but validate at runtime anyway — avoids persisting a
              // surprise value if the DOM gets manipulated by an
              // extension or the options list ever changes shape.
              const value = e.target.value;
              if (
                value === "auto" ||
                value === "light" ||
                value === "dark" ||
                value === "color"
              ) {
                handleTrayIconStyleChange(value);
              }
            }}
          >
            <option value="auto">{t("general_tray_auto")}</option>
            <option value="light">{t("general_tray_light")}</option>
            <option value="dark">{t("general_tray_dark")}</option>
            <option value="color">{t("general_tray_color")}</option>
          </select>
        </SettingRow>

        <SettingRow
          id="language"
          label={t("general_language")}
          description={t("general_language_desc")}
          modified={isKeyModified("language", language)}
          onReset={() => void handleLanguageChange(defaultOf("language"))}
        >
          <select
            className={styles.select}
            value={language}
            aria-label={t("general_language")}
            onChange={(e) => void handleLanguageChange(e.target.value)}
          >
            <option value="en">{t("general_language_en")}</option>
            <option value="es">{t("general_language_es")}</option>
            <option value="pt-BR">{t("general_language_pt_br")}</option>
            <option value="ja">{t("general_language_ja")}</option>
            <option value="zh-CN">{t("general_language_zh_cn")}</option>
            <option value="de">{t("general_language_de")}</option>
            <option value="fr">{t("general_language_fr")}</option>
          </select>
        </SettingRow>
      </SettingGroup>
    </div>
  );
}
