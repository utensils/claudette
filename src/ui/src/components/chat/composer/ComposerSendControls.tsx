import { useTranslation } from "react-i18next";
import { VoiceMeter } from "../VoiceMeter";
import { Button, Icon, LoadingLabel } from "../../ui";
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
  /** A stop has been in flight long enough to show (`usePendingStop`). */
  stopPending?: boolean;
  /** A press on Stop would be ignored right now (`usePendingStop`). */
  stopBlocked?: boolean;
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
  stopPending = false,
  stopBlocked = false,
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
        <div className={styles.voiceStatusText}>
          <LoadingLabel label={t("voice_starting")} />
        </div>
      )}
      {voice.state === "transcribing" && (
        <div className={styles.voiceStatusText}>
          <LoadingLabel
            label={
              voice.activeProvider?.name
                ? t("voice_transcribing_with", { provider: voice.activeProvider.name })
                : t("voice_transcribing")
            }
          />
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
            <Icon name="warning" size={14} className={styles.voiceErrorIcon} aria-hidden="true" />
            <span className={styles.voiceErrorText}>{voice.error}</span>
          </button>
        ) : (
          <button
            type="button"
            className={styles.voiceErrorBtn}
            onClick={() => voice.cancel()}
            title={`${voice.error ?? ""}\n\n${t("voice_error_dismiss_hint")}`}
          >
            <Icon name="warning" size={14} className={styles.voiceErrorIcon} aria-hidden="true" />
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
          <Icon name="close" />
        ) : voice.state === "starting" ? (
          <Icon name="voice" />
        ) : (
          <Icon name="voice" />
        )}
      </button>
      {isRunning ? (
        // While the agent runs: Stop (destructive) and Queue (the one
        // primary action; the normal send path queues mid-turn).
        <>
          <Button
            variant="destructive"
            size="md"
            icon={<Icon name="stop" size={14} />}
            className={styles.runningBtn}
            onClick={onStop}
            disabled={workspaceEnvironmentPreparing}
            // Not `disabled`: a focused Stop keeps keyboard focus. The hook
            // ignores presses while a stop is in flight, for its first 3 s.
            aria-disabled={stopBlocked ? true : undefined}
            aria-busy={stopPending ? true : undefined}
            data-tooltip={sendButtonTooltip}
            aria-label={sendButtonLabel}
          >
            {stopPending ? <LoadingLabel label={t("composer_stop")} /> : t("composer_stop")}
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
          <Icon name="send" />
        </button>
      )}
    </>
  );
}
