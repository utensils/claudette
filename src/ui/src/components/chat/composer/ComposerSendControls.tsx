import { useTranslation } from "react-i18next";
import { AlertCircle, LoaderCircle, Mic, Send, Square, X } from "lucide-react";
import { VoiceMeter } from "../VoiceMeter";
import { Button } from "../../ui";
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
 * and the send button (Stop and Queue while the agent runs).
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
      {isRunning ? (
        // While the agent runs: Stop (destructive) and Queue (the one
        // primary action; the normal send path queues mid-turn).
        <>
          <Button
            variant="destructive"
            size="md"
            icon={<Square size={14} />}
            className={styles.runningBtn}
            onClick={onStop}
            disabled={workspaceEnvironmentPreparing}
            data-tooltip={sendButtonTooltip}
            aria-label={sendButtonLabel}
          >
            {t("composer_stop")}
          </Button>
          <Button
            variant="primary"
            size="md"
            className={styles.runningBtn}
            onClick={onSend}
            disabled={workspaceEnvironmentPreparing || !hasContent}
            data-tooltip={t("composer_queue_tooltip")}
          >
            {t("composer_queue")}
          </Button>
        </>
      ) : (
        <button
          className={styles.sendBtn}
          onClick={onSend}
          disabled={workspaceEnvironmentPreparing || !hasContent}
          data-tooltip={sendButtonTooltip}
          aria-label={sendButtonLabel}
        >
          <Send size={16} />
        </button>
      )}
    </>
  );
}
