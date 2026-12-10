import { useTranslation } from "react-i18next";
import { FACTORIES_FEATURE, useFeatureGate } from "../../client";
import { ConnectionBanner } from "../../shell/ConnectionBanner";
import { Notice } from "../../shell/Notice";
import { PhaseNotice } from "../../shell/PhaseNotice";
import type { ActiveConnection } from "../../types";

export interface FactoriesScreenProps {
  machine: ActiveConnection;
  onPairAgain: () => void;
}

/**
 * The Factories tab, as a capability-gated state only. The host-side
 * factory methods (#1187) are not built, so there is no list, no decisions
 * and no run view yet: the tab says to update the desktop, or, on a host
 * that already advertises `factories`, that this phone cannot read them.
 * It calls no `factory_*` method.
 */
export function FactoriesScreen({ machine, onPairAgain }: FactoriesScreenProps) {
  const { t } = useTranslation("factories");
  const { t: tShell } = useTranslation("shell");
  const gate = useFeatureGate(machine.id, FACTORIES_FEATURE);
  return (
    <>
      <ConnectionBanner connectionId={machine.id} name={machine.name} onPairAgain={onPairAgain} />
      {gate === "supported" ? (
        <Notice glyph="idle" title={t("not_on_phone_title")} body={t("not_on_phone_body", { name: machine.name })} />
      ) : (
        <PhaseNotice phase={gate === "checking" ? "checking" : "update"} machine={machine.name} feature={tShell("tab_factories")} error={null} onRetry={() => undefined} />
      )}
    </>
  );
}
