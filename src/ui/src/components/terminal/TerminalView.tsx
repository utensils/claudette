import { WorkspacePanelHeader } from "../shared/WorkspacePanelHeader";
import { SessionTabs } from "../chat/SessionTabs";
import { TerminalPanel } from "./TerminalPanel";
import styles from "./TerminalView.module.css";

interface TerminalViewProps {
  /** The selected workspace, or null on the dashboard. */
  workspaceId: string | null;
}

/**
 * The main pane when a terminal tab is selected in the workspace tab strip:
 * the workspace header and tab strip (as above a chat, diff or file), then
 * the terminal itself.
 *
 * Everything stays mounted while hidden. `TerminalPanel` owns every live
 * xterm and PTY across workspaces, so unmounting it would dispose the
 * terminals and kill their shells. The header and strip stay too, so the
 * terminal body is the same height hidden or shown: switching between a
 * chat and a terminal never resizes the PTY (which would make the shell or
 * a full-screen program redraw).
 */
export function TerminalView({ workspaceId }: TerminalViewProps) {
  return (
    <div className={styles.view}>
      {workspaceId && (
        <>
          <WorkspacePanelHeader />
          <SessionTabs workspaceId={workspaceId} />
        </>
      )}
      <div className={styles.body}>
        <TerminalPanel />
      </div>
    </div>
  );
}
