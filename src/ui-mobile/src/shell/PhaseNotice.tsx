import { useTranslation } from "react-i18next";
import { PillButton, PillRow } from "../design";
import { Notice } from "./Notice";
import type { Phase } from "./useHostData";

export interface PhaseNoticeProps {
  phase: Exclude<Phase, "content" | "auth">;
  machine: string;
  /** Names the screen in the update sentence ("Workspaces"). */
  feature: string;
  error: string | null;
  onRetry: () => void;
  /** Overrides the loading title ("Loading workspaces"). */
  loadingTitle?: string;
}

/** The screen-sized states every tab shares: connecting, update your desktop, loading, error, unreachable. */
export function PhaseNotice({ phase, machine, feature, error, onRetry, loadingTitle }: PhaseNoticeProps) {
  const { t } = useTranslation("shell");
  switch (phase) {
    case "checking":
      return <Notice glyph="idle" title={t("checking_title")} body={t("checking_body", { name: machine })} />;
    case "update":
      return <Notice glyph="sleeping" title={t("update_title")} body={t("update_body", { feature, name: machine })} />;
    case "loading":
      return <Notice glyph="running" title={loadingTitle ?? t("loading_title")} body={t("loading_body", { name: machine })} />;
    case "error":
      return (
        <Notice
          glyph="stopped"
          title={t("load_error_title", { feature })}
          body={error ?? undefined}
          actions={
            <PillRow>
              <PillButton label={t("retry")} onPress={onRetry} />
            </PillRow>
          }
        />
      );
    case "unreachable":
      return <Notice glyph="sleeping" title={t("unreachable_title")} body={t("unreachable_body", { name: machine })} />;
  }
}
