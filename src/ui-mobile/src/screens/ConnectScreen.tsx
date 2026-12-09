import { useEffect, useState } from "react";
import {
  classifyScan,
  connectSaved,
  forgetConnection,
  listSavedConnections,
  pairWithConnectionString,
  relayStatus,
} from "../services/rpc";
import { isScannerAvailable, scanQr } from "../services/scanner";
import type { ActiveConnection, RelayStatus, SavedConnection } from "../types";
import { errorMessage } from "../client/errors";

interface Props {
  onConnected: (conn: ActiveConnection) => void;
  // Open the relay screen, optionally redeeming a scanned enrolment link.
  onOpenRelay: (enrolLink?: string) => void;
}

export function ConnectScreen({ onConnected, onOpenRelay }: Props) {
  const [saved, setSaved] = useState<SavedConnection[]>([]);
  const [showPaste, setShowPaste] = useState(false);
  const [pasteValue, setPasteValue] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [scannerOk, setScannerOk] = useState(false);
  const [relay, setRelay] = useState<RelayStatus | null>(null);

  useEffect(() => {
    void listSavedConnections().then(setSaved).catch((e) => setError(errorMessage(e)));
    void isScannerAvailable().then(setScannerOk);
    // Reads the app's relay database only; no keychain, no network.
    void relayStatus().then(setRelay).catch(() => setRelay(null));
  }, []);

  const handlePair = async (connectionString: string) => {
    setError(null);
    // One scanner for both flows: a relay enrolment link goes to the
    // relay screen; anything else is a direct pairing string, unchanged.
    if ((await classifyScan(connectionString)) === "relay_enrolment") {
      if (relay && !relay.supported) {
        setError(relay.unsupported_reason ?? "The relay is not available here.");
        return;
      }
      onOpenRelay(connectionString);
      return;
    }
    setBusy(true);
    try {
      const result = await pairWithConnectionString(connectionString);
      onConnected(result.connection);
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const handleScan = async () => {
    setError(null);
    const content = await scanQr();
    if (!content) {
      setError("No QR detected — try again or use Advanced > Paste connection string.");
      return;
    }
    void handlePair(content);
  };

  const handleReconnect = async (id: string) => {
    setError(null);
    setBusy(true);
    try {
      const conn = await connectSaved(id);
      onConnected(conn);
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const handleForget = async (id: string) => {
    setError(null);
    try {
      await forgetConnection(id);
      setSaved((prev) => prev.filter((c) => c.id !== id));
    } catch (e) {
      setError(errorMessage(e));
    }
  };

  return (
    <div className="connect-screen">
      <header className="connect-header">
        <h1>Claudette</h1>
        <p className="subtitle">Pair with your desktop or headless server</p>
      </header>

      {saved.length > 0 && (
        <section className="connect-section">
          <h2 className="section-title">Saved</h2>
          <ul className="conn-list">
            {saved.map((c) => (
              <li key={c.id} className="conn-row">
                <button
                  className="conn-row-main"
                  disabled={busy}
                  onClick={() => void handleReconnect(c.id)}
                >
                  <span className="conn-name">{c.name}</span>
                  <span className="conn-host">
                    {c.host}:{c.port}
                  </span>
                </button>
                <button
                  className="conn-forget"
                  aria-label={`Forget ${c.name}`}
                  onClick={() => void handleForget(c.id)}
                >
                  Forget
                </button>
              </li>
            ))}
          </ul>
        </section>
      )}

      {relay && (
        <section className="connect-section">
          <h2 className="section-title">Relay</h2>
          {relay.supported ? (
            <button
              className="secondary"
              disabled={busy}
              onClick={() => onOpenRelay()}
            >
              {relay.removed
                ? "Relay (needs attention)"
                : relay.enrolled
                  ? "Your machines over the relay"
                  : relay.turned_off
                    ? "Relay (turned off)"
                    : "Add this phone to your relay account"}
            </button>
          ) : (
            <p className="hint">{relay.unsupported_reason}</p>
          )}
        </section>
      )}

      <section className="connect-section">
        <h2 className="section-title">Pair a new server</h2>
        <button
          className="primary"
          disabled={busy}
          onClick={() => void handleScan()}
        >
          {scannerOk ? "Scan QR code" : "Scan QR (preview only on desktop)"}
        </button>
        <button
          className="secondary"
          disabled={busy}
          onClick={() => setShowPaste((v) => !v)}
        >
          {showPaste ? "Cancel" : "Paste connection string"}
        </button>
        {showPaste && (
          <div className="paste-row">
            <input
              className="paste-input"
              placeholder="claudette://host:7683/..."
              value={pasteValue}
              onChange={(e) => setPasteValue(e.target.value)}
              autoCapitalize="off"
              autoCorrect="off"
              spellCheck={false}
            />
            <button
              className="primary"
              disabled={busy || !pasteValue.trim()}
              onClick={() => void handlePair(pasteValue.trim())}
            >
              {busy ? "Pairing…" : "Pair"}
            </button>
          </div>
        )}
        {error && <div className="error">{error}</div>}
      </section>

      <footer className="footnote">
        Pairing is encrypted with TLS + fingerprint pinning. The pairing
        token is one-time; the long-lived session token is stored in this
        app's sandboxed data directory.
        {relay?.supported &&
          relay.store_name &&
          ` Relay sessions are end-to-end encrypted; this phone's relay key stays in ${relay.store_name}.`}
      </footer>
    </div>
  );
}
