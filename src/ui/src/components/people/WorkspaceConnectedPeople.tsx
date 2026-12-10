import { useCallback, useState } from "react";
import { useTranslation } from "react-i18next";
import { relayListPeople } from "../../services/tauri";
import { useAppStore } from "../../stores/useAppStore";
import { Modal } from "../modals/Modal";
import { Button } from "../ui";
import { ConnectedPeople } from "./ConnectedPeople";
import { connectedToWorkspace, shouldLoadPeople } from "./peopleModel";
import styles from "./People.module.css";

/**
 * "Connected people" on a workspace this machine shares (host side): a
 * button naming how many people connected through the relay can see it,
 * opening their controls (role, remove, ask before join). Reads the
 * people the sidebar already loaded; renders nothing on a remote
 * workspace, or while nobody else can see this one.
 */
export function WorkspaceConnectedPeople({
  workspaceId,
  standalone = false,
}: {
  workspaceId: string;
  /** Render inside its own bar (when there is no presence bar to join). */
  standalone?: boolean;
}) {
  const { t } = useTranslation("sidebar");
  const workspace = useAppStore((s) => s.workspaces.find((w) => w.id === workspaceId));
  const status = useAppStore((s) => s.relayStatus);
  const people = useAppStore((s) => s.relayPeople);
  const setRelayPeople = useAppStore((s) => s.setRelayPeople);
  const [open, setOpen] = useState(false);
  const refresh = useCallback(() => {
    relayListPeople()
      .then(setRelayPeople)
      .catch((e) => console.error("Failed to read relay people:", e));
  }, [setRelayPeople]);

  if (!workspace || workspace.remote_connection_id || !shouldLoadPeople(status)) return null;
  const filter = { workspaceId, repositoryId: workspace.repository_id };
  const here = connectedToWorkspace(people, workspaceId, workspace.repository_id);
  if (here.length === 0 && !open) return null;

  const content = (
    <>
      <Button
        size="sm"
        variant="ghost"
        onClick={() => {
          refresh();
          setOpen(true);
        }}
        className={standalone ? undefined : styles.presenceButton}
        data-testid="workspace-connected-people"
      >
        {t("people_connected", { count: here.length })}
      </Button>
      {open && (
        <Modal title={t("people_connected_title")} onClose={() => setOpen(false)}>
          <ConnectedPeople status={status} people={people} refresh={refresh} filter={filter} />
        </Modal>
      )}
    </>
  );
  return standalone ? (
    <div className={styles.workspaceBar} data-testid="workspace-connected-bar">
      {content}
    </div>
  ) : (
    content
  );
}
