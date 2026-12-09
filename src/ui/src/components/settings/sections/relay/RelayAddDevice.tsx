import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import QRCode from "qrcode";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { Button } from "../../../ui";
import { SettingGroup, SettingRow } from "../../SettingRow";
import { relayCreateTicket, relayRevokeTicket } from "../../../../services/tauri";
import { minutesLeft } from "../../../relay/relayModel";
import type { RelayTicket } from "../../../../types/relay";
import styles from "./RelaySettings.module.css";

type Run = (name: string, action: () => Promise<unknown>) => Promise<boolean>;

/** Show a one-time enrolment code (and its link as a QR code). */
export function RelayAddDevice({
  ticket,
  run,
  busy,
}: {
  ticket: RelayTicket | null;
  run: Run;
  busy: string | null;
}) {
  const { t } = useTranslation("settings");
  const canvasRef = useRef<HTMLCanvasElement>(null);
  // When this ticket was first seen, to count down its expiry.
  const [issued, setIssued] = useState<{ id: string; at: number } | null>(null);
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    if (!ticket) return;
    setNow(Date.now());
    setIssued((prev) => (prev?.id === ticket.ticket_id ? prev : { id: ticket.ticket_id, at: Date.now() }));
    const timer = setInterval(() => setNow(Date.now()), 15_000);
    return () => clearInterval(timer);
  }, [ticket]);

  useEffect(() => {
    if (!canvasRef.current || !ticket) return;
    QRCode.toCanvas(canvasRef.current, ticket.qr_url, {
      width: 320,
      margin: 2,
      errorCorrectionLevel: "M",
    }).catch((err) => console.error("Failed to render enrolment QR:", err));
  }, [ticket]);

  return (
    <SettingGroup title={t("relay_add_device_group")}>
      <SettingRow label={t("relay_add_device_group")} description={t("relay_add_device_desc")}>
        <span className={styles.inline}>
          <Button size="sm" disabled={busy !== null} onClick={() => void run("ticket", () => relayCreateTicket(false))}>
            {t("relay_add_device_create")}
          </Button>
          <Button
            size="sm"
            variant="ghost"
            disabled={busy !== null}
            onClick={() => void run("ticket", () => relayCreateTicket(true))}
          >
            {t("relay_add_server_create")}
          </Button>
        </span>
      </SettingRow>
      {ticket && (
        <SettingRow label={t("relay_ticket_code")} stacked>
          <div className={styles.ticket} data-testid="relay-ticket">
            <div className={styles.qrFrame}>
              <canvas ref={canvasRef} className={styles.qrCanvas} role="img" aria-label={t("relay_ticket_qr_label")} />
            </div>
            <div className={styles.stack}>
              <span className={styles.code}>{ticket.code}</span>
              <span className={styles.meta}>
                {t("relay_ticket_expires", {
                  minutes: minutesLeft(ticket.expires_in, issued?.at ?? now, now),
                })}
              </span>
              <span className={styles.inline}>
                <Button size="sm" onClick={() => void writeText(ticket.qr_url)}>
                  {t("relay_ticket_copy_link")}
                </Button>
                <Button size="sm" variant="ghost" disabled={busy !== null} onClick={() => void run("revoke-ticket", relayRevokeTicket)}>
                  {t("relay_ticket_revoke")}
                </Button>
              </span>
            </div>
          </div>
        </SettingRow>
      )}
    </SettingGroup>
  );
}
