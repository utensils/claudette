import { useCallback, useEffect, useRef, useState } from "react";
import {
  relayBeginEnrol,
  relayCancel,
  relayConfirmEnrol,
  relayConnect,
  relayDevices,
  relayPollEnrol,
  relayPollSignIn,
  relayStartSignIn,
  relayStatus,
  relayTurnOff,
  relayTurnOn,
} from "../services/rpc";
import { scanQr } from "../services/scanner";
import type {
  ActiveConnection,
  EnrolStarted,
  RelayDevice,
  RelayStatus,
  SignInStarted,
} from "../types";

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
  | { kind: "signing-in"; started: SignInStarted }
  | { kind: "waiting"; started: EnrolStarted }
  | { kind: "confirm"; accountFingerprint: string }
  | { kind: "devices" };

const ENROL_POLL_MS = 2000;

// A poll error that ends the flow (the Rust side or the relay has dropped
// it). Anything else, such as a network blip, is retried.
function isFatal(e: unknown): boolean {
  return /expired|No enrolment|No sign-in|not started/i.test(String(e));
}

// Relay sign-in, enrolment and the account's machines (#1122). Every
// relay operation runs in Rust core; this screen only steps through it.
export function RelayScreen({ initialLink, onConnected, onBack }: Props) {
  const [status, setStatus] = useState<RelayStatus | null>(null);
  const [phase, setPhase] = useState<Phase>({ kind: "loading" });
  const [devices, setDevices] = useState<RelayDevice[]>([]);
  const [relayUrl, setRelayUrl] = useState("");
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const redeemed = useRef(false);

  const loadDevices = useCallback(async () => {
    setError(null);
    setBusy(true);
    try {
      setDevices(await relayDevices());
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }, []);

  const begin = useCallback(async (linkOrUrl: string, typedCode?: string) => {
    setError(null);
    setBusy(true);
    try {
      const started = await relayBeginEnrol(linkOrUrl, typedCode);
      setPhase({ kind: "waiting", started });
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }, []);

  useEffect(() => {
    void relayStatus()
      .then((s) => {
        setStatus(s);
        if (!s.supported) {
          setPhase({ kind: "choose" });
        } else if (s.turned_off) {
          setPhase({ kind: "off" });
        } else if (s.enrolled) {
          setPhase({ kind: "devices" });
          void loadDevices();
        } else {
          setPhase({ kind: "choose" });
          if (initialLink && !redeemed.current) {
            redeemed.current = true;
            void begin(initialLink);
          }
        }
      })
      .catch((e) => {
        setError(String(e));
        setPhase({ kind: "choose" });
      });
  }, [initialLink, begin, loadDevices]);

  // Poll the enrolment while it waits for the other device: one request
  // at a time, results ignored once the phase has moved on, and transient
  // errors retried until the enrolment expires.
  useEffect(() => {
    if (phase.kind !== "waiting") return;
    let cancelled = false;
    let inFlight = false;
    const deadline = Date.now() + phase.started.expires_in * 1000;
    const timer = window.setInterval(() => {
      if (inFlight || cancelled) return;
      if (Date.now() > deadline) {
        setError("The request expired before it was approved. Start again.");
        void relayCancel();
        setPhase({ kind: "choose" });
        return;
      }
      inFlight = true;
      relayPollEnrol()
        .then((p) => {
          if (cancelled) return;
          if (p.state === "pending") {
            setError(null);
          } else if (p.state === "denied") {
            setError("The other device declined this phone.");
            setPhase({ kind: "choose" });
          } else if (p.state === "confirm_account") {
            setError(null);
            setPhase({
              kind: "confirm",
              accountFingerprint: p.account_fingerprint,
            });
          } else {
            setError(null);
            setPhase({ kind: "devices" });
            void relayStatus().then(setStatus);
            void loadDevices();
          }
        })
        .catch((e) => {
          if (cancelled) return;
          if (isFatal(e)) {
            setError(String(e));
            setPhase({ kind: "choose" });
          } else {
            setError(`${String(e)} Retrying…`);
          }
        })
        .finally(() => {
          inFlight = false;
        });
    }, ENROL_POLL_MS);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [phase, loadDevices]);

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
        setError("Sign-in expired. Start again.");
        void relayCancel();
        setPhase({ kind: "choose" });
        return;
      }
      inFlight = true;
      relayPollSignIn()
        .then((p) => {
          if (cancelled) return;
          if (p.state === "pending") {
            setError(null);
          } else if (p.state === "denied") {
            setError("Sign-in was declined.");
            setPhase({ kind: "choose" });
          } else {
            setError(null);
            setPhase({ kind: "waiting", started: p });
          }
        })
        .catch((e) => {
          if (cancelled) return;
          if (isFatal(e)) {
            setError(String(e));
            setPhase({ kind: "choose" });
          } else {
            setError(`${String(e)} Retrying…`);
          }
        })
        .finally(() => {
          inFlight = false;
        });
    }, every);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [phase]);

  const handleScan = async () => {
    setError(null);
    const content = await scanQr();
    if (!content) {
      setError("No QR detected. Try again, or enter the relay address and code.");
      return;
    }
    void begin(content);
  };

  const handleSignIn = async () => {
    setError(null);
    setBusy(true);
    try {
      const started = await relayStartSignIn(relayUrl);
      setPhase({ kind: "signing-in", started });
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const handleConfirm = async (matches: boolean) => {
    setError(null);
    setBusy(true);
    try {
      await relayConfirmEnrol(matches);
      setPhase({ kind: "devices" });
      void relayStatus().then(setStatus);
      void loadDevices();
    } catch (e) {
      setError(
        matches
          ? String(e)
          : "Not enrolled: the fingerprints did not match. Nothing was trusted.",
      );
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
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const handleTurnOff = async () => {
    setError(null);
    try {
      await relayTurnOff();
      setDevices([]);
      setStatus(await relayStatus());
      setPhase({ kind: "off" });
    } catch (e) {
      setError(String(e));
    }
  };

  const handleTurnOn = async () => {
    setError(null);
    try {
      await relayTurnOn();
      setStatus(await relayStatus());
      setPhase({ kind: "devices" });
      void loadDevices();
    } catch (e) {
      setError(String(e));
    }
  };

  const copyLink = async (url: string) => {
    try {
      await navigator.clipboard.writeText(url);
      setError(null);
    } catch {
      setError("Could not copy. Select the link and copy it instead.");
    }
  };

  return (
    <div className="shell">
      <header className="header header-row">
        <div>
          <h1>Relay</h1>
          <p className="subtitle">
            {status?.relay_url ?? "Reach your machines from anywhere"}
          </p>
        </div>
        <button className="ghost-btn" onClick={onBack}>
          Back
        </button>
      </header>
      <main className="main">
        {phase.kind === "loading" && <p className="status">Loading…</p>}

        {status && !status.supported && (
          <p className="hint">{status.unsupported_reason}</p>
        )}

        {phase.kind === "choose" && status?.supported && (
          <>
            <section className="connect-section">
              <h2 className="section-title">Add this phone to your account</h2>
              <p className="hint">
                On your desktop, open Relay, choose Add a device, then scan the
                QR code it shows.
              </p>
              <button
                className="primary"
                disabled={busy}
                onClick={() => void handleScan()}
              >
                Scan QR code
              </button>
            </section>
            <section className="connect-section">
              <h2 className="section-title">Or enter it by hand</h2>
              <input
                className="paste-input"
                placeholder="relay.example.com"
                value={relayUrl}
                onChange={(e) => setRelayUrl(e.target.value)}
                autoCapitalize="off"
                autoCorrect="off"
                spellCheck={false}
              />
              <input
                className="paste-input"
                placeholder="Code from Add a device"
                value={code}
                onChange={(e) => setCode(e.target.value)}
                autoCapitalize="characters"
                autoCorrect="off"
                spellCheck={false}
              />
              <button
                className="secondary"
                disabled={busy || !relayUrl.trim() || !code.trim()}
                onClick={() => void begin(relayUrl, code)}
              >
                Use code
              </button>
              <button
                className="secondary"
                disabled={busy || !relayUrl.trim()}
                onClick={() => void handleSignIn()}
              >
                Sign in with single sign-on
              </button>
            </section>
          </>
        )}

        {phase.kind === "off" && (
          <section className="connect-section">
            <h2 className="section-title">The relay is turned off</h2>
            <p className="hint">
              This phone is still in your relay account. Turn the relay back on
              to reach your machines. To remove the phone from the account,
              revoke it from your desktop.
            </p>
            <button className="primary" onClick={() => void handleTurnOn()}>
              Turn the relay on
            </button>
          </section>
        )}

        {phase.kind === "signing-in" && (
          <section className="connect-section">
            <h2 className="section-title">Finish signing in</h2>
            <p className="hint">
              Open this link in your browser and check that it shows the code{" "}
              <strong className="fingerprint">{phase.started.user_code}</strong>.
            </p>
            <a
              className="relay-link"
              href={phase.started.browser_url}
              target="_blank"
              rel="noreferrer"
            >
              {phase.started.browser_url}
            </a>
            <button
              className="secondary"
              onClick={() => void copyLink(phase.started.browser_url)}
            >
              Copy link
            </button>
            <p className="status">Waiting for sign-in…</p>
            <button className="secondary" onClick={() => void handleCancel()}>
              Cancel
            </button>
          </section>
        )}

        {phase.kind === "waiting" && (
          <section className="connect-section">
            <h2 className="section-title">Approve on your other device</h2>
            <p className="hint">
              Your desktop shows a request from this phone. Approve it only if
              it shows this fingerprint:
            </p>
            <p className="fingerprint">{phase.started.device_fingerprint}</p>
            <p className="status">Waiting for approval…</p>
            <button className="secondary" onClick={() => void handleCancel()}>
              Cancel
            </button>
          </section>
        )}

        {phase.kind === "confirm" && (
          <section className="connect-section">
            <h2 className="section-title">Check the account</h2>
            <p className="hint">
              Does the device that approved this phone show this account
              fingerprint?
            </p>
            <p className="fingerprint">{phase.accountFingerprint}</p>
            <button
              className="primary"
              disabled={busy}
              onClick={() => void handleConfirm(true)}
            >
              They match
            </button>
            <button
              className="secondary"
              disabled={busy}
              onClick={() => void handleConfirm(false)}
            >
              They don't match
            </button>
          </section>
        )}

        {phase.kind === "devices" && (
          <section className="connect-section">
            <h2 className="section-title">Your machines</h2>
            {devices.length === 0 && !busy && (
              <p className="hint">
                No other machines in this account yet. Turn on the relay on
                your desktop to see it here.
              </p>
            )}
            <ul className="conn-list">
              {devices.map((d) => {
                const reachable = d.online?.connectable === true;
                return (
                  <li key={d.device_id} className="conn-row">
                    <button
                      className="conn-row-main"
                      disabled={busy || !reachable}
                      onClick={() => void handleConnect(d)}
                    >
                      <span className="conn-name">{d.name}</span>
                      <span className="conn-host">
                        {d.kind} ·{" "}
                        {reachable
                          ? "online"
                          : d.online
                            ? "online, not accepting sessions"
                            : "offline"}
                      </span>
                    </button>
                  </li>
                );
              })}
            </ul>
            <button
              className="secondary"
              disabled={busy}
              onClick={() => void loadDevices()}
            >
              {busy ? "Working…" : "Refresh"}
            </button>
            <button className="secondary" onClick={() => void handleTurnOff()}>
              Turn off the relay on this phone
            </button>
          </section>
        )}

        {error && <div className="error">{error}</div>}
      </main>
    </div>
  );
}
