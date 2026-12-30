import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { GroupedList, ListRow, NavBar, PillButton, PillRow, SectionHeader, TextInputRow } from "../design";
import { Screen } from "../shell/Screen";
import styles from "./RelayScreen.module.css";
import { relayApi } from "../services/rpc";
import { scanQr } from "../services/scanner";
import type {
  ActiveConnection,
  EnrolProgress,
  EnrolStarted,
  RelayDevice,
  RelayStatus,
  SignInStarted,
} from "../types";
import { errorMessage } from "../client/errors";
import { useMobileClient } from "../client";

interface Props {
  // An enrolment link scanned on the connect screen, to redeem at once.
  initialLink?: string;
  onConnected: (conn: ActiveConnection) => void;
  onBack: () => void;
}

type Phase =
  | { kind: "loading" }
  | { kind: "choose" }
  | { kind: "off" }
  // The enrolment no longer works; the reason comes from Rust.
  | { kind: "removed"; reason: string }
  // A link was scanned on a phone that is already in an account.
  | { kind: "already"; link: string }
  | { kind: "signing-in"; started: SignInStarted }
  | { kind: "waiting"; started: EnrolStarted }
  | { kind: "confirm"; accountFingerprint: string }
  | { kind: "devices" };

const ENROL_POLL_MS = 2000;
const DEVICES_REFRESH_MS = 10000;

// Relay sign-in, enrolment and the account's machines (#1122). Every
// relay operation runs in Rust core; this screen only steps through it and
// never interprets error text: progress states say whether to go on.
export function RelayScreen({ initialLink, onConnected, onBack }: Props) {
  const { t } = useTranslation("relay");
  const client = useMobileClient();
  const {
    relayBeginEnrol,
    relayCancel,
    relayConfirmEnrol,
    relayConnect,
    relayDevices,
    relayPollEnrol,
    relayPollSignIn,
    relayReset,
    relayStartSignIn,
    relayStatus,
    relayTurnOff,
    relayTurnOn,
  } = useMemo(() => relayApi(client), [client]);
  const [status, setStatus] = useState<RelayStatus | null>(null);
  const [phase, setPhase] = useState<Phase>({ kind: "loading" });
  const [devices, setDevices] = useState<RelayDevice[]>([]);
  const [relayUrl, setRelayUrl] = useState("");
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const redeemed = useRef(false);

  // Re-read the status after a failure: if the enrolment turned out to be
  // gone, show that instead of a generic error.
  const checkRemoved = useCallback(async (): Promise<boolean> => {
    const s = await relayStatus();
    setStatus(s);
    if (s.removed) {
      setPhase({ kind: "removed", reason: s.removed });
      return true;
    }
    return false;
  }, [relayStatus]);

  const loadDevices = useCallback(
    async (quiet = false) => {
      if (!quiet) {
        setError(null);
        setBusy(true);
      }
      try {
        setDevices(await relayDevices());
        setError(null);
      } catch (e) {
        if (!(await checkRemoved())) setError(errorMessage(e));
      } finally {
        if (!quiet) setBusy(false);
      }
    },
    [checkRemoved, relayDevices],
  );

  // Resolves to whether the enrolment started.
  const begin = useCallback(
    async (
      linkOrUrl: string,
      typedCode?: string,
      replace = false,
    ): Promise<boolean> => {
      setError(null);
      setBusy(true);
      try {
        const started = await relayBeginEnrol(linkOrUrl, typedCode, replace);
        setPhase({ kind: "waiting", started });
        return true;
      } catch (e) {
        setError(errorMessage(e));
        return false;
      } finally {
        setBusy(false);
      }
    },
    [relayBeginEnrol],
  );

  // "Remove and add again": the old enrolment may be gone even if the
  // redeem failed, so re-read the status and offer a fresh start.
  const handleReplace = async (link: string) => {
    if (await begin(link, undefined, true)) return;
    try {
      setStatus(await relayStatus());
    } catch {
      // Keep the redeem error on screen.
    }
    setPhase({ kind: "choose" });
  };

  const enrolled = useCallback(() => {
    setError(null);
    setPhase({ kind: "devices" });
    void relayStatus().then(setStatus);
    void loadDevices();
  }, [loadDevices, relayStatus]);

  useEffect(() => {
    void relayStatus()
      .then((s) => {
        setStatus(s);
        const link = initialLink && !redeemed.current ? initialLink : null;
        if (link) redeemed.current = true;
        if (!s.supported) {
          setPhase({ kind: "choose" });
        } else if (link && (s.enrolled || s.turned_off || s.removed)) {
          setPhase({ kind: "already", link });
        } else if (s.removed) {
          setPhase({ kind: "removed", reason: s.removed });
        } else if (s.turned_off) {
          setPhase({ kind: "off" });
        } else if (s.enrolled) {
          setPhase({ kind: "devices" });
          void loadDevices();
        } else {
          setPhase({ kind: "choose" });
          if (link) void begin(link);
        }
      })
      .catch((e) => {
        setError(errorMessage(e));
        setPhase({ kind: "choose" });
      });
  }, [initialLink, begin, loadDevices, relayStatus]);

  const applyEnrolProgress = useCallback(
    (p: EnrolProgress) => {
      switch (p.state) {
        case "pending":
          setError(null);
          break;
        case "retrying":
          setError(t("retrying", { message: p.message }));
          break;
        case "denied":
          setError(t("declined"));
          setPhase({ kind: "choose" });
          break;
        case "failed":
          setError(p.message);
          setPhase({ kind: "choose" });
          break;
        case "confirm_account":
          setError(null);
          setPhase({
            kind: "confirm",
            accountFingerprint: p.account_fingerprint,
          });
          break;
        case "enrolled":
          enrolled();
          break;
      }
    },
    [enrolled, t],
  );

  // Poll the enrolment while it waits for the other device: one request
  // at a time, results ignored once the phase has moved on.
  useEffect(() => {
    if (phase.kind !== "waiting") return;
    let cancelled = false;
    let inFlight = false;
    const deadline = Date.now() + phase.started.expires_in * 1000;
    const timer = window.setInterval(() => {
      if (inFlight || cancelled) return;
      if (Date.now() > deadline) {
        setError(t("expired"));
        void relayCancel();
        setPhase({ kind: "choose" });
        return;
      }
      inFlight = true;
      relayPollEnrol()
        .then((p) => {
          if (!cancelled) applyEnrolProgress(p);
        })
        .catch((e) => {
          if (cancelled) return;
          setError(errorMessage(e));
          setPhase({ kind: "choose" });
        })
        .finally(() => {
          inFlight = false;
        });
    }, ENROL_POLL_MS);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [phase, applyEnrolProgress, t, relayCancel, relayPollEnrol]);

  // Poll single sign-on at the interval the relay asked for, the same way.
  useEffect(() => {
    if (phase.kind !== "signing-in") return;
    let cancelled = false;
    let inFlight = false;
    const deadline = Date.now() + phase.started.expires_in * 1000;
    const every = Math.max(phase.started.interval, 2) * 1000;
    const timer = window.setInterval(() => {
      if (inFlight || cancelled) return;
      if (Date.now() > deadline) {
        setError(t("signin_expired"));
        void relayCancel();
        setPhase({ kind: "choose" });
        return;
      }
      inFlight = true;
      relayPollSignIn()
        .then((p) => {
          if (cancelled) return;
          switch (p.state) {
            case "pending":
              setError(null);
              break;
            case "retrying":
              setError(t("retrying", { message: p.message }));
              break;
            case "denied":
              setError(t("signin_declined"));
              setPhase({ kind: "choose" });
              break;
            case "failed":
              setError(p.message);
              setPhase({ kind: "choose" });
              break;
            case "enrolling":
              setError(null);
              setPhase({ kind: "waiting", started: p });
              break;
          }
        })
        .catch((e) => {
          if (cancelled) return;
          setError(errorMessage(e));
          setPhase({ kind: "choose" });
        })
        .finally(() => {
          inFlight = false;
        });
    }, every);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [phase, t, relayCancel, relayPollSignIn]);

  // Keep the machine list current while it is shown.
  useEffect(() => {
    if (phase.kind !== "devices") return;
    const timer = window.setInterval(
      () => void loadDevices(true),
      DEVICES_REFRESH_MS,
    );
    return () => window.clearInterval(timer);
  }, [phase.kind, loadDevices]);

  const handleScan = async () => {
    setError(null);
    const outcome = await scanQr();
    if (!outcome.ok) {
      setError(outcome.reason === "denied" ? t("camera_denied") : t("no_qr"));
      return;
    }
    void begin(outcome.content);
  };

  const handleSignIn = async () => {
    setError(null);
    setBusy(true);
    try {
      const started = await relayStartSignIn(relayUrl);
      setPhase({ kind: "signing-in", started });
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const handleConfirm = async (matches: boolean) => {
    setError(null);
    setBusy(true);
    try {
      applyEnrolProgress(await relayConfirmEnrol(matches));
    } catch (e) {
      setError(errorMessage(e));
      setPhase({ kind: "choose" });
    } finally {
      setBusy(false);
    }
  };

  const handleCancel = async () => {
    await relayCancel();
    setPhase({ kind: "choose" });
  };

  const handleConnect = async (device: RelayDevice) => {
    setError(null);
    setBusy(true);
    try {
      onConnected(await relayConnect(device.device_id));
    } catch (e) {
      if (!(await checkRemoved())) setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const handleTurnOff = async () => {
    setError(null);
    setBusy(true);
    try {
      await relayTurnOff();
      setDevices([]);
      setStatus(await relayStatus());
      setPhase({ kind: "off" });
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const handleTurnOn = async () => {
    setError(null);
    setBusy(true);
    try {
      await relayTurnOn();
      setStatus(await relayStatus());
      setPhase({ kind: "devices" });
      void loadDevices();
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const handleReset = async () => {
    setError(null);
    setBusy(true);
    try {
      await relayReset();
      setDevices([]);
      setStatus(await relayStatus());
      setPhase({ kind: "choose" });
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const copyLink = async (url: string) => {
    try {
      await navigator.clipboard.writeText(url);
      setError(null);
    } catch {
      setError(t("copy_failed"));
    }
  };

  const fingerprint = (value: string) => <p className={styles.fingerprint}>{value}</p>;
  const hint = (text: string) => <p className={styles.hint}>{text}</p>;

  return (
    <Screen header={<NavBar variant="compact" title={t("title")} subtitle={status?.relay_url ?? t("subtitle")} onBack={onBack} />}>
      {phase.kind === "loading" ? hint(t("loading")) : null}

      {status && !status.supported ? hint(status.unsupported_reason ?? "") : null}

      {phase.kind === "choose" && status?.supported ? (
        <>
          <section className={styles.section}>
            <SectionHeader title={t("add_title")} />
            {hint(t("add_body"))}
            <PillRow>
              <PillButton label={t("scan")} variant="primary" disabled={busy} onPress={() => void handleScan()} />
            </PillRow>
          </section>
          <section className={styles.section}>
            <SectionHeader title={t("by_hand")} />
            <TextInputRow
              label={t("relay_address")}
              placeholder={t("relay_address_placeholder")}
              value={relayUrl}
              onChange={setRelayUrl}
              autoCapitalize="none"
              autoCorrect="off"
              spellCheck={false}
              inputMode="url"
            />
            <TextInputRow
              label={t("code_label")}
              placeholder={t("code_placeholder")}
              value={code}
              onChange={setCode}
              autoCapitalize="none"
              autoCorrect="off"
              spellCheck={false}
            />
            <PillRow>
              <PillButton
                label={t("use_code")}
                disabled={busy || !relayUrl.trim() || !code.trim()}
                onPress={() => void begin(relayUrl, code)}
              />
              <PillButton
                label={t("sso")}
                variant="ghost"
                disabled={busy || !relayUrl.trim()}
                onPress={() => void handleSignIn()}
              />
            </PillRow>
          </section>
        </>
      ) : null}

      {phase.kind === "already" ? (
        <section className={styles.section}>
          <SectionHeader title={t("already_title")} />
          {hint(t("already_body", { url: status?.relay_url ?? "" }))}
          <PillRow>
            <PillButton label={t("replace")} disabled={busy} onPress={() => void handleReplace(phase.link)} />
            <PillButton
              label={t("keep")}
              variant="ghost"
              disabled={busy}
              onPress={() =>
                setPhase(
                  status?.removed
                    ? { kind: "removed", reason: status.removed }
                    : status?.turned_off
                      ? { kind: "off" }
                      : { kind: "devices" },
                )
              }
            />
          </PillRow>
        </section>
      ) : null}

      {phase.kind === "removed" ? (
        <section className={styles.section}>
          <SectionHeader title={t("removed_title")} />
          {hint(phase.reason)}
          <PillRow>
            <PillButton label={t("remove")} disabled={busy} onPress={() => void handleReset()} />
          </PillRow>
        </section>
      ) : null}

      {phase.kind === "off" ? (
        <section className={styles.section}>
          <SectionHeader title={t("off_title")} />
          {hint(t("off_body"))}
          <PillRow>
            <PillButton label={t("turn_on")} disabled={busy} onPress={() => void handleTurnOn()} />
            <PillButton label={t("remove")} variant="ghost" disabled={busy} onPress={() => void handleReset()} />
          </PillRow>
        </section>
      ) : null}

      {phase.kind === "signing-in" ? (
        <section className={styles.section}>
          <SectionHeader title={t("signin_title")} />
          {hint(t("signin_body"))}
          {fingerprint(phase.started.user_code)}
          <a className={styles.link} href={phase.started.browser_url} target="_blank" rel="noreferrer">
            {phase.started.browser_url}
          </a>
          {hint(t("signin_waiting"))}
          <PillRow>
            <PillButton label={t("copy_link")} variant="ghost" onPress={() => void copyLink(phase.started.browser_url)} />
            <PillButton label={t("cancel")} variant="ghost" onPress={() => void handleCancel()} />
          </PillRow>
        </section>
      ) : null}

      {phase.kind === "waiting" ? (
        <section className={styles.section}>
          <SectionHeader title={t("approve_title")} />
          {hint(t("approve_body"))}
          {fingerprint(phase.started.device_fingerprint)}
          {hint(t("approve_waiting"))}
          <PillRow>
            <PillButton label={t("cancel")} variant="ghost" onPress={() => void handleCancel()} />
          </PillRow>
        </section>
      ) : null}

      {phase.kind === "confirm" ? (
        <section className={styles.section}>
          <SectionHeader title={t("confirm_title")} />
          {hint(t("confirm_body"))}
          {fingerprint(phase.accountFingerprint)}
          <PillRow>
            <PillButton label={t("match")} variant="primary" disabled={busy} onPress={() => void handleConfirm(true)} />
            <PillButton label={t("no_match")} variant="ghost" disabled={busy} onPress={() => void handleConfirm(false)} />
          </PillRow>
        </section>
      ) : null}

      {phase.kind === "devices" ? (
        <section className={styles.section}>
          <SectionHeader title={t("machines")} />
          {devices.length === 0 && !busy && !error ? hint(t("no_machines")) : null}
          <GroupedList label={t("machines")}>
            {devices.map((d) => {
              const reachable = d.online?.connectable === true;
              const state = reachable ? t("online") : d.online ? t("online_busy") : t("offline");
              return (
                <ListRow
                  key={d.device_id}
                  title={d.name}
                  subtitle={`${d.kind} · ${state}`}
                  onPress={busy || !reachable ? undefined : () => void handleConnect(d)}
                />
              );
            })}
          </GroupedList>
          <PillRow>
            <PillButton label={busy ? t("working") : t("refresh")} variant="ghost" disabled={busy} onPress={() => void loadDevices()} />
            <PillButton label={t("turn_off")} variant="ghost" disabled={busy} onPress={() => void handleTurnOff()} />
          </PillRow>
        </section>
      ) : null}

      {error ? (
        <p role="alert" className={styles.hint}>
          {error}
        </p>
      ) : null}
    </Screen>
  );
}
