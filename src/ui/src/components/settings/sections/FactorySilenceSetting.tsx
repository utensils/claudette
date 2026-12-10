import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { getAppSetting, setAppSetting } from "../../../services/tauri";
import { SettingRow } from "../SettingRow";
import settings from "../Settings.module.css";

export const SILENCE_SETTING_KEY = "factory_silence_threshold_seconds";
/** What `src/factory/stall.rs` uses when the setting is unset or not a whole number. */
export const DEFAULT_SILENCE_SECONDS = 600;
/** The most the control accepts: one day. */
export const MAX_SILENCE_SECONDS = 86_400;
/** The backend raises anything lower to this. */
export const MIN_SILENCE_SECONDS = 30;

/** The stored value as the backend reads it: a whole number, else the default. */
export function storedSilenceSeconds(raw: string | null): number {
  const text = raw?.trim() ?? "";
  return /^[+-]?\d+$/.test(text) ? Math.max(Number(text), MIN_SILENCE_SECONDS) : DEFAULT_SILENCE_SECONDS;
}

/** A typed value as a whole number of seconds, or null when it is not one. */
export function parseSilenceSeconds(text: string): number | null {
  const trimmed = text.trim();
  if (!/^\d+$/.test(trimmed)) return null;
  const n = Number(trimmed);
  return Number.isSafeInteger(n) ? n : null;
}

/**
 * Settings, "Factories": how long a factory run may say nothing before the
 * factory calls it silent and nudges it. Saved on blur; a value under the
 * minimum (or not a whole number) is refused with the reason, and the saved
 * value stays.
 */
export function FactorySilenceSetting() {
  const { t } = useTranslation("factorySettings");
  const [saved, setSaved] = useState(DEFAULT_SILENCE_SECONDS);
  const [text, setText] = useState(String(DEFAULT_SILENCE_SECONDS));
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    getAppSetting(SILENCE_SETTING_KEY)
      .then((raw) => {
        if (cancelled) return;
        const n = storedSilenceSeconds(raw);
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
    if (n === null) {
      setError(t("silence.invalid"));
      setText(String(saved));
      return;
    }
    if (n < MIN_SILENCE_SECONDS) {
      setError(t("silence.too_low", { min: MIN_SILENCE_SECONDS }));
      setText(String(saved));
      return;
    }
    if (n > MAX_SILENCE_SECONDS) {
      setError(t("silence.too_high", { max: MAX_SILENCE_SECONDS }));
      setText(String(saved));
      return;
    }
    setError(null);
    if (n === saved) return;
    try {
      await setAppSetting(SILENCE_SETTING_KEY, String(n));
      setSaved(n);
    } catch (err) {
      setError(String(err));
      setText(String(saved));
    }
  };

  return (
    <SettingRow
      label={t("silence.label")}
      description={
        <>
          {t("silence.description", { default: DEFAULT_SILENCE_SECONDS, min: MIN_SILENCE_SECONDS })}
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
        aria-label={t("silence.label")}
        aria-invalid={error ? true : undefined}
        value={text}
        onChange={(e) => setText(e.target.value)}
        onBlur={() => void commit()}
      />
    </SettingRow>
  );
}
