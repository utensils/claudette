import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { getAppSetting, setAppSetting } from "../../../services/tauri";
import { SettingRow } from "../SettingRow";
import settings from "../Settings.module.css";
import { parseSilenceSeconds } from "./FactorySilenceSetting";

export const LEAD_ASK_TIMEOUT_SETTING_KEY = "factory_lead_ask_timeout_seconds";
/** What `src/factory/member_asks.rs` uses when the setting is unset or not a whole number. */
export const DEFAULT_LEAD_ASK_TIMEOUT_SECONDS = 300;
/** The backend raises anything lower to this. */
export const MIN_LEAD_ASK_TIMEOUT_SECONDS = 30;
/** The backend caps anything higher at this: one hour. */
export const MAX_LEAD_ASK_TIMEOUT_SECONDS = 3600;

/** The stored value as the backend reads it: a whole number (clamped to the minimum and maximum), else the default. */
export function storedLeadAskTimeoutSeconds(raw: string | null): number {
  const text = raw?.trim() ?? "";
  if (!/^\d+$/.test(text)) return DEFAULT_LEAD_ASK_TIMEOUT_SECONDS;
  return Math.min(Math.max(Number(text), MIN_LEAD_ASK_TIMEOUT_SECONDS), MAX_LEAD_ASK_TIMEOUT_SECONDS);
}

/**
 * Settings, "Factories": how long the lead has to decide a member's
 * permission ask before it goes to you (recipes with "Lead decides" only).
 * Saved on blur; a value under the minimum or not a whole number is refused
 * with the reason, and the saved value stays.
 */
export function FactoryLeadAskTimeoutSetting() {
  const { t } = useTranslation("factorySettings");
  const [saved, setSaved] = useState(DEFAULT_LEAD_ASK_TIMEOUT_SECONDS);
  const [text, setText] = useState(String(DEFAULT_LEAD_ASK_TIMEOUT_SECONDS));
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    getAppSetting(LEAD_ASK_TIMEOUT_SETTING_KEY)
      .then((raw) => {
        if (cancelled) return;
        const n = storedLeadAskTimeoutSeconds(raw);
        setSaved(n);
        setText(String(n));
      })
      .catch((err) => {
        if (!cancelled) setError(String(err));
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const commit = async () => {
    const n = parseSilenceSeconds(text);
    const refuse = (message: string) => {
      setError(message);
      setText(String(saved));
    };
    if (n === null) return refuse(t("lead_ask_timeout.invalid"));
    if (n < MIN_LEAD_ASK_TIMEOUT_SECONDS) {
      return refuse(t("lead_ask_timeout.too_low", { min: MIN_LEAD_ASK_TIMEOUT_SECONDS }));
    }
    if (n > MAX_LEAD_ASK_TIMEOUT_SECONDS) {
      return refuse(t("lead_ask_timeout.too_high", { max: MAX_LEAD_ASK_TIMEOUT_SECONDS }));
    }
    setError(null);
    if (n === saved) return;
    try {
      await setAppSetting(LEAD_ASK_TIMEOUT_SETTING_KEY, String(n));
      setSaved(n);
    } catch (err) {
      refuse(String(err));
    }
  };

  return (
    <SettingRow
      label={t("lead_ask_timeout.label")}
      description={
        <>
          {t("lead_ask_timeout.description", {
            default: DEFAULT_LEAD_ASK_TIMEOUT_SECONDS,
            min: MIN_LEAD_ASK_TIMEOUT_SECONDS,
          })}
          {error && (
            <div role="alert" className={settings.error}>
              {error}
            </div>
          )}
        </>
      }
    >
      <input
        className={settings.numberInput}
        type="text"
        inputMode="numeric"
        aria-label={t("lead_ask_timeout.label")}
        aria-invalid={error ? true : undefined}
        value={text}
        onChange={(e) => setText(e.target.value)}
        onBlur={() => void commit()}
      />
    </SettingRow>
  );
}
