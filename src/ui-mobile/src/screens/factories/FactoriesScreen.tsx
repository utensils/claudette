import { useState } from "react";
import { useTranslation } from "react-i18next";
import { FACTORIES_FEATURE, useFeatureGate } from "../../client";
import { ConnectionBanner } from "../../shell/ConnectionBanner";
import { PhaseNotice } from "../../shell/PhaseNotice";
import type { ActiveConnection } from "../../types";
import { FactoryList } from "./FactoryList";
import { FactoryView } from "./FactoryView";

export interface FactoriesScreenProps {
  machine: ActiveConnection;
  onPairAgain: () => void;
}

/**
 * The Factories tab: the machine's factories, and one factory with its
 * decisions. Read and decide only; the shell hides the tab on a host that
 * does not advertise `factories`, and this screen says so if it is reached
 * anyway. Which factory is open is the screen's own state, so a tab change
 * returns to the list, but the data each view loaded is kept.
 */
export function FactoriesScreen({ machine, onPairAgain }: FactoriesScreenProps) {
  const { t: tShell } = useTranslation("shell");
  const gate = useFeatureGate(machine.id, FACTORIES_FEATURE);
  const [open, setOpen] = useState<string | null>(null);

  if (gate !== "supported") {
    return (
      <>
        <ConnectionBanner connectionId={machine.id} name={machine.name} onPairAgain={onPairAgain} />
        <PhaseNotice phase={gate === "checking" ? "checking" : "update"} machine={machine.name} feature={tShell("tab_factories")} error={null} onRetry={() => undefined} />
      </>
    );
  }
  return open === null ? (
    <FactoryList machine={machine} onPairAgain={onPairAgain} onOpen={setOpen} />
  ) : (
    <FactoryView key={open} machine={machine} factoryId={open} onBack={() => setOpen(null)} onPairAgain={onPairAgain} />
  );
}
