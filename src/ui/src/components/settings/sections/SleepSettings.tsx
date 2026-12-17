import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { getAppSetting, setAppSetting } from "../../../services/tauri";
import { SettingGroup, SettingRow, SettingToggle } from "../SettingRow";
import { defaultBool, defaultOf, isKeyModified } from "../registry";
import {
  MAX_IDLE_MINUTES,
  MAX_WAKE_EARLY_MINUTES,
  MIN_IDLE_MINUTES,
  idleOptions,
  idleUnit,
  parseStoredBool,
  parseStoredMinutes,
  wakeEarlyOptions,
} from "../sleepSettingsLogic";
import settingsStyles from "../Settings.module.css";
import styles from "../SleepSettings.module.css";

const ENABLED = "auto_sleep_enabled";
const IDLE = "auto_sleep_idle_minutes";
const ONLY_WAITING = "auto_sleep_only_when_waiting";
const WAKE_EARLY = "auto_sleep_wake_early_minutes";
const RETURN = "auto_sleep_return_after_run";

const DEFAULT_IDLE = Number(defaultOf(IDLE));
const DEFAULT_WAKE_EARLY = Number(defaultOf(WAKE_EARLY));

export function SleepSettings() {
  const { t } = useTranslation("settings");
  const [enabled, setEnabled] = useState(defaultBool(ENABLED));
  const [idle, setIdle] = useState(DEFAULT_IDLE);
  const [onlyWaiting, setOnlyWaiting] = useState(defaultBool(ONLY_WAITING));
  const [wakeEarly, setWakeEarly] = useState(DEFAULT_WAKE_EARLY);
  const [returnAfterRun, setReturnAfterRun] = useState(defaultBool(RETURN));
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    const read = (key: string, apply: (raw: string | null) => void) =>
      getAppSetting(key)
        .then((raw) => alive && apply(raw))
        .catch(() => {});
    void read(ENABLED, (r) => setEnabled(parseStoredBool(r, defaultBool(ENABLED))));
    void read(IDLE, (r) => setIdle(parseStoredMinutes(r, DEFAULT_IDLE, MIN_IDLE_MINUTES, MAX_IDLE_MINUTES)));
    void read(ONLY_WAITING, (r) => setOnlyWaiting(parseStoredBool(r, defaultBool(ONLY_WAITING))));
    void read(WAKE_EARLY, (r) =>
      setWakeEarly(parseStoredMinutes(r, DEFAULT_WAKE_EARLY, 0, MAX_WAKE_EARLY_MINUTES)),
    );
    void read(RETURN, (r) => setReturnAfterRun(parseStoredBool(r, defaultBool(RETURN))));
    return () => {
      alive = false;
    };
  }, []);

  // Optimistic write; roll back and show the error if it fails.
  const save = async <T,>(key: string, next: T, previous: T, set: (v: T) => void, raw: string) => {
    set(next);
    try {
      setError(null);
      await setAppSetting(key, raw);
    } catch (e) {
      set(previous);
      setError(String(e));
    }
  };
  const saveBool = (key: string, current: boolean, set: (v: boolean) => void, next = !current) =>
    save(key, next, current, set, next ? "true" : "false");
  const saveMinutes = (key: string, current: number, set: (v: number) => void, next: number) =>
    save(key, next, current, set, String(next));

  const idleLabel = (minutes: number) => {
    const { unit, count } = idleUnit(minutes);
    return t(unit === "hours" ? "sleep_idle_after_hours" : "sleep_idle_after_minutes", { count });
  };
  const wakeEarlyLabel = (minutes: number) =>
    minutes === 0 ? t("sleep_wake_early_none") : t("sleep_wake_early_minutes", { count: minutes });

  const off = !enabled;

  return (
    <div>
      <h2 className={settingsStyles.sectionTitle}>{t("nav_sleep")}</h2>
      {error && <div className={settingsStyles.error}>{error}</div>}

      <SettingGroup title={t("sleep_heading")}>
        <SettingRow
          id="auto-sleep"
          label={t("sleep_auto")}
          labelText={t("sleep_auto")}
          description={t("sleep_auto_desc")}
          modified={isKeyModified(ENABLED, String(enabled)) || isKeyModified(IDLE, String(idle))}
          onReset={() => {
            if (enabled !== defaultBool(ENABLED)) void saveBool(ENABLED, enabled, setEnabled, defaultBool(ENABLED));
            if (idle !== DEFAULT_IDLE) void saveMinutes(IDLE, idle, setIdle, DEFAULT_IDLE);
          }}
        >
          <div className={styles.controls}>
            <select
              className={settingsStyles.select}
              aria-label={t("sleep_idle_time")}
              value={idle}
              disabled={off}
              onChange={(e) => void saveMinutes(IDLE, idle, setIdle, Number(e.target.value))}
            >
              {idleOptions(idle).map((m) => (
                <option key={m} value={m}>
                  {idleLabel(m)}
                </option>
              ))}
            </select>
            <SettingToggle
              checked={enabled}
              label={t("sleep_auto")}
              onChange={(next) => void saveBool(ENABLED, enabled, setEnabled, next)}
            />
          </div>
        </SettingRow>

        <SettingRow
          id="auto-sleep-only-waiting"
          disabled={off}
          label={t("sleep_only_waiting")}
          labelText={t("sleep_only_waiting")}
          description={t("sleep_only_waiting_desc")}
          modified={isKeyModified(ONLY_WAITING, String(onlyWaiting))}
          onReset={() => void saveBool(ONLY_WAITING, onlyWaiting, setOnlyWaiting, defaultBool(ONLY_WAITING))}
        >
          <SettingToggle
            checked={onlyWaiting}
            label={t("sleep_only_waiting")}
            disabled={off}
            onChange={(next) => void saveBool(ONLY_WAITING, onlyWaiting, setOnlyWaiting, next)}
          />
        </SettingRow>

        <SettingRow
          id="auto-sleep-wake-early"
          disabled={off}
          label={t("sleep_wake_early")}
          labelText={t("sleep_wake_early")}
          description={t("sleep_wake_early_desc")}
          modified={isKeyModified(WAKE_EARLY, String(wakeEarly))}
          onReset={() => void saveMinutes(WAKE_EARLY, wakeEarly, setWakeEarly, DEFAULT_WAKE_EARLY)}
        >
          <select
            className={settingsStyles.select}
            aria-label={t("sleep_wake_early")}
            value={wakeEarly}
            disabled={off}
            onChange={(e) => void saveMinutes(WAKE_EARLY, wakeEarly, setWakeEarly, Number(e.target.value))}
          >
            {wakeEarlyOptions(wakeEarly).map((m) => (
              <option key={m} value={m}>
                {wakeEarlyLabel(m)}
              </option>
            ))}
          </select>
        </SettingRow>

        <SettingRow
          id="auto-sleep-return"
          disabled={off}
          label={t("sleep_return_after_run")}
          labelText={t("sleep_return_after_run")}
          description={t("sleep_return_after_run_desc")}
          modified={isKeyModified(RETURN, String(returnAfterRun))}
          onReset={() => void saveBool(RETURN, returnAfterRun, setReturnAfterRun, defaultBool(RETURN))}
        >
          <SettingToggle
            checked={returnAfterRun}
            label={t("sleep_return_after_run")}
            disabled={off}
            onChange={(next) => void saveBool(RETURN, returnAfterRun, setReturnAfterRun, next)}
          />
        </SettingRow>
      </SettingGroup>
    </div>
  );
}
