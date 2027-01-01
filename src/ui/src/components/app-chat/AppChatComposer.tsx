import { useId, useLayoutEffect, useRef, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { Button, Icon } from "../ui";
import styles from "./ClaudetteChat.module.css";

interface AppChatComposerProps {
  running: boolean;
  autoFocus: boolean;
  onSend: () => void;
  onStop: () => void;
}

function fitDraft(input: HTMLTextAreaElement) {
  input.style.height = "auto";
  input.style.height = `${input.scrollHeight}px`;
}

export function AppChatComposer({ running, autoFocus, onSend, onStop }: AppChatComposerProps) {
  const { t } = useTranslation("appChat");
  const draft = useAppStore((s) => s.appChatDraft);
  const setDraft = useAppStore((s) => s.setAppChatDraft);
  const sending = useAppStore((s) => s.appChatSending);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const hintId = useId();
  const canSend = !running && !sending && !!draft.trim();
  const action = running ? t("stop") : t("send");

  useLayoutEffect(() => {
    if (inputRef.current) fitDraft(inputRef.current);
  }, [draft]);

  // Reflow wrapped lines on panel resize, ignoring our own height changes.
  useLayoutEffect(() => {
    const input = inputRef.current;
    if (!input) return;
    let width = input.clientWidth;
    let frame = 0;
    const observer = new ResizeObserver(() => {
      if (width === input.clientWidth) return;
      width = input.clientWidth;
      // Changing the observed box during delivery causes a resize loop warning.
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => fitDraft(input));
    });
    observer.observe(input);
    return () => {
      observer.disconnect();
      cancelAnimationFrame(frame);
    };
  }, []);

  function handleKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.key !== "Enter" || event.shiftKey) return;
    // WebKit can end composition just before dispatching the confirming Enter.
    if (event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return;
    event.preventDefault();
    if (canSend && !event.repeat) onSend();
  }

  return (
    <div className={styles.composerWrap}>
      <div className={styles.composerBox}>
        <textarea
          ref={inputRef}
          className={styles.composerInput}
          rows={1}
          autoFocus={autoFocus}
          value={draft}
          placeholder={t("composer_placeholder")}
          aria-label={t("composer_placeholder")}
          aria-describedby={hintId}
          onChange={(event) => setDraft(event.target.value)}
          onKeyDown={handleKeyDown}
        />
        <Button
          className={styles.composerAction}
          variant={running ? "destructive" : canSend ? "primary" : "ghost"}
          aria-label={action}
          title={action}
          disabled={!running && !canSend}
          onClick={() => {
            inputRef.current?.focus();
            if (running) onStop();
            else onSend();
          }}
        >
          <Icon name={running ? "stop" : "send"} />
        </Button>
      </div>
      <div id={hintId} className={styles.composerHint}>
        {running ? t("composer_running_hint") : t("composer_hint")}
      </div>
    </div>
  );
}
