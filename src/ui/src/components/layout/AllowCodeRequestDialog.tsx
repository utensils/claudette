import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  ALLOW_CODE_REQUESTED,
  ALLOW_CODE_REQUEST_CLOSED,
  answerAllowCodeRequest,
  type AllowCodeRequest,
} from "../../services/tauri";
import { markCodeAllowed } from "../../utils/codeTrust";
import { Modal } from "../modals/Modal";
import shared from "../modals/shared.module.css";
import { Button } from "../ui";

/**
 * Asks before a request from the local socket (`claudette workspace
 * allow-code`) may allow a fork's code: an agent could have sent it. Kept out
 * of `activeModal`, so it never replaces a dialog the user is filling in.
 */
export function AllowCodeRequestDialog() {
  const { t } = useTranslation("chat");
  const { t: tCommon } = useTranslation("common");
  const [request, setRequest] = useState<AllowCodeRequest | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const cancel = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    const requested = listen<AllowCodeRequest>(ALLOW_CODE_REQUESTED, ({ payload }) => {
      setError(null);
      setRequest(payload);
    });
    const closed = listen<{ request_id: string }>(ALLOW_CODE_REQUEST_CLOSED, ({ payload }) => {
      setRequest((r) => (r?.request_id === payload.request_id ? null : r));
    });
    return () => {
      void requested.then((off) => off());
      void closed.then((off) => off());
    };
  }, []);

  // Enter must not allow anything when the dialog appears while typing.
  useEffect(() => {
    if (request) cancel.current?.focus();
  }, [request]);

  if (!request && !error) return null;

  const close = () => {
    setRequest(null);
    setError(null);
  };
  const answer = async (allowed: boolean) => {
    if (!request) return close();
    setBusy(true);
    try {
      await answerAllowCodeRequest(request.request_id, allowed);
      if (allowed) markCodeAllowed(request.workspace_id);
      close();
    } catch (e) {
      if (allowed) setError(String(e));
      else close();
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal title={t("untrusted_code_request_title")} onClose={() => void answer(false)}>
      {request && (
        <p>
          {t("untrusted_code_request_message", {
            name: request.workspace_name,
            commit: request.head_sha.slice(0, 7),
          })}
        </p>
      )}
      {error && (
        <div className={shared.error} role="alert">
          {t("untrusted_code_allow_failed", { error })}
        </div>
      )}
      <div className={shared.actions}>
        <Button ref={cancel} variant="secondary" onClick={() => void answer(false)}>
          {tCommon("cancel")}
        </Button>
        {request && !error && (
          <Button onClick={() => void answer(true)} disabled={busy}>
            {t("untrusted_code_allow")}
          </Button>
        )}
      </div>
    </Modal>
  );
}
