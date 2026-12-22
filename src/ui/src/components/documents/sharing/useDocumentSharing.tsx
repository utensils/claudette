import { useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import { Icon, MenuItem } from "../../ui";
import { PageDialog } from "./PageDialog";
import { ShareDialog } from "./ShareDialog";
import { pagesOffered, sharingOffered } from "./shareModel";

/**
 * "Share…" and "Public page or private link…" for a document menu, and the
 * dialogs they open. Each item shows only when the relay offers it (the
 * `mailbox` and `pages` features) and this device is enrolled. The dialogs
 * live outside the menu, which unmounts when it closes.
 */
export function useDocumentSharing(
  documentId: string,
  version: number | null,
): { menuItems: (close: () => void) => ReactNode; dialogs: ReactNode } {
  const { t } = useTranslation("documents");
  const share = useAppStore((s) => sharingOffered(s.relayStatus));
  const pages = useAppStore((s) => pagesOffered(s.relayStatus));
  const [open, setOpen] = useState<"share" | "page" | null>(null);
  // The version the dialog was opened on: it keeps it if the pane moves on.
  const [openVersion, setOpenVersion] = useState<number | null>(null);

  const menuItems = (close: () => void) => (
    <>
      {share && (
        <MenuItem
          icon={<Icon name="share" />}
          disabled={version === null}
          onSelect={() => {
            close();
            setOpenVersion(version);
            setOpen("share");
          }}
        >
          {t("share.menu_item")}
        </MenuItem>
      )}
      {pages && (
        <MenuItem
          icon={<Icon name="link" />}
          disabled={version === null}
          onSelect={() => {
            close();
            setOpenVersion(version);
            setOpen("page");
          }}
        >
          {t("pages.menu_item")}
        </MenuItem>
      )}
    </>
  );

  const dismiss = () => setOpen(null);
  const dialogs =
    openVersion === null ? null : open === "share" ? (
      <ShareDialog documentId={documentId} version={openVersion} onClose={dismiss} />
    ) : open === "page" ? (
      <PageDialog documentId={documentId} version={openVersion} onClose={dismiss} />
    ) : null;

  return { menuItems, dialogs };
}
