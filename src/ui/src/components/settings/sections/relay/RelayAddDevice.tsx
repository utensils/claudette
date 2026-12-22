import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import QRCode from "qrcode";
import { Button } from "../../../ui";
import { SettingGroup, SettingRow } from "../../SettingRow";
import { relayCreateTicket, relayRevokeTicket } from "../../../../services/tauri";
import { minutesLeft } from "../../../relay/relayModel";
import type { RelayTicket } from "../../../../types/relay";
import styles from "./RelaySettings.module.css";

type Run = (name: string, action: () => Promise<unknown>) => Promise<boolean>;

/** Show a one-time enrolment code and its QR code until it expires. The
 *  link holds the ticket secret, so it is shown only as the QR code. */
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
  const [now, setNow] = useState(() => Date.now());
  const minutes = ticket ? minutesLeft(ticket.expires_at_ms, now) : 0;
  const live = ticket !== null && minutes > 0;

  useEffect(() => {
    if (!ticket) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1_000);
    return () => clearInterval(timer);
  }, [ticket]);

  useEffect(() => {
    if (!canvasRef.current || !ticket || !live) return;
    QRCode.toCanvas(canvasRef.current, ticket.qr_url, {
      width: 320,
      margin: 2,
      errorCorrectionLevel: "M",
    }).catch((err) => console.error("Failed to render enrolment QR:", err));
  }, [ticket, live]);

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
      {ticket && !live && (
        <SettingRow label={t("relay_ticket_code")}>
          <span className={styles.meta} data-testid="relay-ticket-expired">
            {t("relay_ticket_expired")}
          </span>
        </SettingRow>
      )}
      {ticket && live && (
        <SettingRow label={t("relay_ticket_code")} stacked>
          <div className={styles.ticket} data-testid="relay-ticket">
            <div className={styles.qrFrame}>
              <canvas ref={canvasRef} className={styles.qrCanvas} role="img" aria-label={t("relay_ticket_qr_label")} />
            </div>
            <div className={styles.stack}>
              <span className={styles.code}>{ticket.code}</span>
              <span className={styles.meta}>
                {t("relay_ticket_expires", { minutes })}
              </span>
              <span className={styles.inline}>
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
