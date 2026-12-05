import { useTranslation } from "react-i18next";
import { AlertCircle, LoaderCircle, Mic, Send, Square, X } from "lucide-react";
import { VoiceMeter } from "../VoiceMeter";
import type { useComposerVoice } from "./useComposerVoice";
import styles from "./ComposerSendControls.module.css";

type ComposerVoice = ReturnType<typeof useComposerVoice>;

interface ComposerSendControlsProps {
  voiceState: ComposerVoice;
  openVoiceSettings: () => void;
  isRunning: boolean;
  workspaceEnvironmentPreparing: boolean;
  /** The composer holds text or attachments. */
  hasContent: boolean;
  onSend: () => void;
  onStop: () => void | Promise<void>;
  sendButtonLabel: string;
  sendButtonTooltip: string;
}

/**
 * The right end of the composer toolbar: voice status, the mic button,
 * and the send / stop button.
 */
export function ComposerSendControls({
  voiceState,
  openVoiceSettings,
  isRunning,
  workspaceEnvironmentPreparing,
  hasContent,
  onSend,
  onStop,
  sendButtonLabel,
  sendButtonTooltip,
}: ComposerSendControlsProps) {
  const { t } = useTranslation("chat");
  const {
    voice,
    voiceErrorOpensSettings,
    voiceButtonLabel,
    voiceButtonTooltip,
    useDynamicMeter,
  } = voiceState;

  return (
    <>
      {voice.state === "recording" && (
        <VoiceMeter
          elapsedSeconds={voice.elapsedSeconds}
          useDynamicMeter={useDynamicMeter}
        />
      )}
      {voice.state === "starting" && (
        <div className={styles.voiceStatusText} aria-live="polite">
          <LoaderCircle
            size={12}
            className={styles.voiceStatusSpinner}
            aria-hidden="true"
          />
          <span>{t("voice_starting")}</span>
        </div>
      )}
      {voice.state === "transcribing" && (
        <div className={styles.voiceStatusText} aria-live="polite">
          <LoaderCircle
            size={12}
            className={styles.voiceStatusSpinner}
            aria-hidden="true"
          />
          <span>
            {voice.activeProvider?.name
              ? t("voice_transcribing_with", { provider: voice.activeProvider.name })
              : t("voice_transcribing")}
          </span>
        </div>
      )}
      {voice.state === "error" && voice.error && (
        voiceErrorOpensSettings ? (
          <button
            type="button"
            className={styles.voiceErrorBtn}
            onClick={openVoiceSettings}
            title={voice.error}
          >
            <AlertCircle size={12} className={styles.voiceErrorIcon} aria-hidden="true" />
            <span className={styles.voiceErrorText}>{voice.error}</span>
          </button>
        ) : (
          <button
            type="button"
            className={styles.voiceErrorBtn}
            onClick={() => voice.cancel()}
            title={`${voice.error ?? ""}\n\n${t("voice_error_dismiss_hint")}`}
          >
            <AlertCircle size={12} className={styles.voiceErrorIcon} aria-hidden="true" />
            <span className={styles.voiceErrorText}>{voice.error}</span>
          </button>
        )
      )}
      <button
        type="button"
        className={`${styles.voiceBtn} ${voice.state === "recording" ? styles.voiceBtnRecording : ""} ${voice.state === "transcribing" || voice.state === "starting" ? styles.voiceBtnTranscribing : ""}`}
        onClick={() => {
          if (voice.state === "recording") voice.stop();
          else if (
            voice.state === "transcribing" ||
            voice.state === "starting"
          )
            voice.cancel();
          else void voice.start();
        }}
        disabled={isRunning || workspaceEnvironmentPreparing}
        data-tooltip={voiceButtonTooltip}
        aria-label={voiceButtonLabel}
      >
        {voice.state === "transcribing" ? (
          <X size={16} />
        ) : voice.state === "starting" ? (
          <LoaderCircle size={16} className={styles.voiceStatusSpinner} />
        ) : (
          <Mic size={16} />
        )}
      </button>
      <button
        className={`${styles.sendBtn} ${isRunning ? styles.sendBtnStop : ""}`}
        onClick={isRunning ? onStop : onSend}
        disabled={
          workspaceEnvironmentPreparing ||
          (!isRunning && !hasContent)
        }
        data-tooltip={sendButtonTooltip}
        aria-label={sendButtonLabel}
      >
        {isRunning ? <Square size={16} /> : <Send size={16} />}
      </button>
    </>
  );
}
