import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import { Button } from "../../ui";
import { PageDialog } from "./PageDialog";
import { ShareDialog } from "./ShareDialog";
import { pagesOffered, sharingOffered } from "./shareModel";

/** "Share…" and "Public page or private link…" as buttons, for the review
 *  view's actions. Each shows only when the relay offers it. */
export function SharingButtons({ documentId, version }: { documentId: string; version: number }) {
  const { t } = useTranslation("documents");
  const share = useAppStore((s) => sharingOffered(s.relayStatus));
  const pages = useAppStore((s) => pagesOffered(s.relayStatus));
  const [open, setOpen] = useState<{ kind: "share" | "page"; version: number } | null>(null);
  const close = () => setOpen(null);
  return (
    <>
      {share && (
        <Button size="sm" onClick={() => setOpen({ kind: "share", version })}>
          {t("share.menu_item")}
        </Button>
      )}
      {pages && (
        <Button size="sm" onClick={() => setOpen({ kind: "page", version })}>
          {t("pages.menu_item")}
        </Button>
      )}
      {open?.kind === "share" && (
        <ShareDialog documentId={documentId} version={open.version} onClose={close} />
      )}
      {open?.kind === "page" && (
        <PageDialog documentId={documentId} version={open.version} onClose={close} />
      )}
    </>
  );
}
