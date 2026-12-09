import { useTranslation } from "react-i18next";
import { useFeatureGate } from "../client";
import { Notice } from "./Notice";

export interface FeatureTabProps {
  connectionId: string;
  machine: string;
  /** The host feature the tab needs. */
  feature: string;
  /** Names the tab in the sentence ("Factories"). */
  name: string;
}

/**
 * A tab whose screen is not on this phone yet. While the host's features are
 * unknown it says connecting; on a host without the feature it says to update
 * the desktop; otherwise it says the screen is coming.
 */
export function FeatureTab({ connectionId, machine, feature, name }: FeatureTabProps) {
  const { t } = useTranslation("shell");
  const gate = useFeatureGate(connectionId, feature);
  if (gate === "checking") {
    return <Notice glyph="idle" title={t("checking_title")} body={t("checking_body", { name: machine })} />;
  }
  if (gate === "unsupported") {
    return (
      <Notice glyph="sleeping" title={t("update_title")} body={t("update_body", { feature: name, name: machine })} />
    );
  }
  return <Notice glyph="idle" title={t("soon_title", { feature: name })} body={t("soon_body")} />;
}
