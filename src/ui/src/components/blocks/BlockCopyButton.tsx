import { useEffect, useRef, useState } from "react";
import { Icon } from "../ui/Icon";
import { useBlockHost } from "./host";

type CopyState = "idle" | "copied" | "error";
const RESET_MS = 1500;

/** The copy action in a block's header. Writes through the host, so the kit
 *  never touches the clipboard itself. Renders nothing without `copyText`. */
export function BlockCopyButton({ source, className }: { source: () => string | null; className?: string }) {
  const host = useBlockHost();
  const { t } = host;
  const [state, setState] = useState<CopyState>("idle");
  const timer = useRef<number | null>(null);
  useEffect(
    () => () => {
      if (timer.current !== null) window.clearTimeout(timer.current);
    },
    [],
  );
  if (!host.copyText) return null;
  const copyText = host.copyText;

  const settle = (next: CopyState) => {
    if (timer.current !== null) window.clearTimeout(timer.current);
    setState(next);
    timer.current = window.setTimeout(() => {
      timer.current = null;
      setState("idle");
    }, RESET_MS);
  };
  const onClick = async () => {
    const text = source();
    if (!text) return settle("error");
    try {
      await copyText(text);
      settle("copied");
    } catch {
      settle("error");
    }
  };
  const tooltip = state === "copied" ? t("rich_block_copied") : t("rich_block_copy");
  return (
    <button
      type="button"
      className={className}
      onClick={() => void onClick()}
      title={tooltip}
      aria-label={t("rich_block_copy")}
      aria-live="polite"
      data-state={state}
    >
      <Icon name={state === "copied" ? "check" : "copy"} size={14} />
    </button>
  );
}
