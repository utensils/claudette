import { useAppStore } from "../../stores/useAppStore";
import { AddRepoModal } from "./AddRepoModal";
import { AddRemoteModal } from "./AddRemoteModal";
import { PairRemoteModal } from "./PairRemoteModal";
import { BulkCleanupArchivedModal } from "./BulkCleanupArchivedModal";
import { DeleteWorkspaceModal } from "./DeleteWorkspaceModal";
import { RemoveRepoModal } from "./RemoveRepoModal";
import { RelinkRepoModal } from "./RelinkRepoModal";
import { RollbackModal } from "./RollbackModal";
import { ShareModal } from "./ShareModal";
import { ConfirmSetupScriptModal } from "./ConfirmSetupScriptModal";
import { ConfirmArchiveScriptModal } from "./ConfirmArchiveScriptModal";
import { McpSelectionModal } from "./McpSelectionModal";
import { ImportWorktreesModal } from "./ImportWorktreesModal";
import { ConfirmNightlyChannelModal } from "./ConfirmNightlyChannelModal";
import { MissingCliModal } from "./MissingCliModal";
import { KeyboardShortcutsModal } from "./KeyboardShortcutsModal";
import { EnvTrustModal } from "./EnvTrustModal";
import { RequiredInputsModal } from "./RequiredInputsModal";
import { CreateScheduledTaskModal } from "./CreateScheduledTaskModal";
import { UsageModal } from "../usage/UsageModal";
import { MetricDetailModal } from "../metrics/detail/MetricDetailModal";
import { METRIC_DETAIL_MODAL } from "../metrics/detail/types";
import { LazyFactoryView, lazyView } from "../factory/lazyView";

// Loaded only when someone opens it.
const CreateFactoryModal = lazyView(() =>
  import("./CreateFactoryModal").then((m) => m.CreateFactoryModal),
);

export function ModalRouter() {
  const activeModal = useAppStore((s) => s.activeModal);

  switch (activeModal) {
    case "addRepo":
      return <AddRepoModal />;
    case "addRemote":
      return <AddRemoteModal />;
    case "pairRemote":
      return <PairRemoteModal />;
    case "deleteWorkspace":
      return <DeleteWorkspaceModal />;
    case "bulkCleanupArchived":
      return <BulkCleanupArchivedModal />;
    case "removeRepo":
      return <RemoveRepoModal />;
    case "relinkRepo":
      return <RelinkRepoModal />;
    case "rollback":
      return <RollbackModal />;
    case "share":
      return <ShareModal />;
    case "confirmSetupScript":
      return <ConfirmSetupScriptModal />;
    case "confirmArchiveScript":
      return <ConfirmArchiveScriptModal />;
    case "mcpSelection":
      return <McpSelectionModal />;
    case "importWorktrees":
      return <ImportWorktreesModal />;
    case "confirmNightlyChannel":
      return <ConfirmNightlyChannelModal />;
    case "missingCli":
      return <MissingCliModal />;
    case "keyboard-shortcuts":
      return <KeyboardShortcutsModal />;
    case "usage":
      return <UsageModal />;
    case "envTrust":
      return <EnvTrustModal />;
    case "requiredInputs":
      return <RequiredInputsModal />;
    case "createScheduledTask":
      return <CreateScheduledTaskModal />;
    case METRIC_DETAIL_MODAL:
      return <MetricDetailModal />;
    case "createFactory":
      return (
        <LazyFactoryView views={[CreateFactoryModal]}>
          <CreateFactoryModal />
        </LazyFactoryView>
      );
    default:
      return null;
  }
}
