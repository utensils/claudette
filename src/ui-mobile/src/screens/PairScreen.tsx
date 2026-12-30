import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  BottomSheet,
  Card,
  GroupedList,
  Icon,
  IconButton,
  ListRow,
  PillButton,
  PillRow,
  SectionHeader,
  StatusGlyph,
  TextInputRow,
  type StatusGlyphState,
} from "../design";
import {
  errorMessage,
  useConnectionStatus,
  useInbox,
  useMobileClient,
} from "../client";
import { isScannerAvailable, openCameraSettings, scanQr } from "../services/scanner";
import { Screen } from "../shell/Screen";
import { longAgo, useNow } from "../shell/time";
import type { ActiveConnection, PairResult, RelayStatus, SavedConnection, ScanKind } from "../types";
import { SecretStorageNotice, useSecretStorage } from "./SecretStorageNotice";
import styles from "./PairScreen.module.css";

type Saved = Pick<SavedConnection, "id" | "name" | "host" | "port">;

export interface PairScreenProps {
  onOpen: (machine: ActiveConnection) => void;
  /** Open the relay screen, optionally redeeming a scanned enrolment link. */
  onOpenRelay: (enrolLink?: string) => void;
}

/**
 * The first screen. Scan the QR code on the desktop, or enter its code; saved
 * machines below show what is waiting on each, or when it was last seen.
 */
export function PairScreen({ onOpen, onOpenRelay }: PairScreenProps) {
  const { t } = useTranslation("pair");
  const client = useMobileClient();
  const [saved, setSaved] = useState<Saved[] | null>(null);
  const [scanner, setScanner] = useState<boolean | null>(null);
  const [relay, setRelay] = useState<RelayStatus | null>(null);
  const [showCode, setShowCode] = useState(false);
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [cameraDenied, setCameraDenied] = useState(false);
  const [manage, setManage] = useState(false);
  const storage = useSecretStorage();
  // Everything below needs the secret store, so nothing else is offered
  // until it opens. Unknown (`null`) is not a problem.
  const storageProblem = storage.status && storage.status.state !== "ready" ? storage.status : null;

  useEffect(() => {
    let live = true;
    client
      .command<Saved[]>("list_saved_connections")
      .then((list) => {
        if (!live) return;
        setError(null);
        setSaved(list);
        // Connect each saved machine in the background so its counts are live.
        for (const m of list) void client.connect(m.id).catch(() => undefined);
      })
      .catch((e: unknown) => {
        if (!live) return;
        setSaved([]);
        setError(errorMessage(e));
      });
    void isScannerAvailable().then((ok) => live && setScanner(ok));
    // Reads the app's relay database only; no keychain, no network.
    client
      .command<RelayStatus>("relay_status")
      .then((r) => live && setRelay(r))
      .catch(() => live && setRelay(null));
    return () => {
      live = false;
    };
  }, [client, storage.generation]);

  const pair = useCallback(
    async (text: string) => {
      setError(null);
      setBusy(true);
      try {
        // One scanner for both flows: a relay enrolment link goes to the relay
        // screen; anything else is a direct pairing string.
        const kind = await client.command<ScanKind>("classify_scan", { content: text });
        if (kind === "relay_enrolment") {
          if (relay && !relay.supported) setError(relay.unsupported_reason ?? t("relay_unavailable"));
          else onOpenRelay(text);
          return;
        }
        const result = await client.command<PairResult>("pair_with_connection_string", { connectionString: text });
        // Pairing leaves the link supervised; this syncs the client's view of it.
        await client.connect(result.connection.id).catch(() => undefined);
        onOpen({ id: result.connection.id, name: result.connection.name });
      } catch (e) {
        setError(errorMessage(e));
      } finally {
        setBusy(false);
      }
    },
    [client, onOpen, onOpenRelay, relay, t],
  );

  const scan = async () => {
    setError(null);
    setCameraDenied(false);
    const outcome = await scanQr();
    if (outcome.ok) {
      void pair(outcome.content);
    } else if (outcome.reason === "denied") {
      setCameraDenied(true);
    } else if (outcome.reason === "unavailable") {
      setError(t("scan_unavailable"));
    } else {
      setError(t("scan_nothing"));
    }
  };

  const forget = async (id: string) => {
    setError(null);
    try {
      await client.command("forget_connection", { id });
      client.remove(id);
      setSaved((prev) => (prev ? prev.filter((m) => m.id !== id) : prev));
    } catch (e) {
      setError(errorMessage(e));
    }
  };

  const machines = saved ?? [];

  const intro = (
    <header className={styles.intro}>
      <span className={styles.tile} aria-hidden="true">
        <Icon name="chat" size={28} />
      </span>
      <h1 className={styles.title}>{t("title")}</h1>
      <p className={styles.body}>{t("body")}</p>
    </header>
  );

  if (storageProblem) {
    return (
      <Screen>
        {intro}
        <SecretStorageNotice problem={storageProblem} onReset={storage.reset} onRetry={storage.check} />
      </Screen>
    );
  }

  return (
    <Screen>
      {intro}

      <Card as="section" className={styles.scan}>
        {scanner === false ? <p className={styles.hint}>{t("scan_preview_only")}</p> : null}
        <PillRow>
          <PillButton
            label={t("scan")}
            variant="primary"
            disabled={busy || scanner === false}
            onPress={() => void scan()}
          />
        </PillRow>
        {cameraDenied ? (
          <div role="alert" className={styles.alert}>
            <span>{t("camera_denied")}</span>
            <PillRow>
              <PillButton label={t("open_settings")} variant="ghost" onPress={() => void openCameraSettings()} />
            </PillRow>
          </div>
        ) : null}
      </Card>

      {error ? (
        <p role="alert" className={styles.error}>
          {error}
        </p>
      ) : null}

      {machines.length > 0 ? (
        <section className={styles.section} aria-label={t("saved")}>
          <SectionHeader
            title={t("saved")}
            trailing={<IconButton icon="more" variant="plain" label={t("manage")} onPress={() => setManage(true)} />}
          />
          <GroupedList label={t("saved")}>
            {machines.map((m) => (
              <SavedMachine key={m.id} machine={m} onOpen={() => onOpen({ id: m.id, name: m.name })} />
            ))}
          </GroupedList>
        </section>
      ) : null}

      <PillRow>
        <PillButton
          label={showCode ? t("hide_code") : t("enter_code")}
          variant="ghost"
          onPress={() => setShowCode((v) => !v)}
        />
      </PillRow>
      {showCode ? (
        <div className={styles.code}>
          <TextInputRow
            label={t("code_label")}
            placeholder={t("code_placeholder")}
            value={code}
            onChange={setCode}
            autoCapitalize="none"
            autoCorrect="off"
            spellCheck={false}
            inputMode="url"
            onSubmit={() => code.trim() && void pair(code.trim())}
          />
          <PillRow>
            <PillButton
              label={busy ? t("pairing") : t("pair")}
              disabled={busy || !code.trim()}
              onPress={() => void pair(code.trim())}
            />
          </PillRow>
        </div>
      ) : null}
      {relay ? (
        <section className={styles.section} aria-label={t("relay_section")}>
          <SectionHeader title={t("relay_section")} />
          {relay.supported ? (
            <PillRow>
              <PillButton
                label={
                  relay.removed
                    ? t("relay_attention")
                    : relay.enrolled
                      ? t("relay_machines")
                      : relay.turned_off
                        ? t("relay_off")
                        : t("relay_add")
                }
                variant="ghost"
                disabled={busy}
                onPress={() => onOpenRelay()}
              />
            </PillRow>
          ) : (
            <p className={styles.hint}>{relay.unsupported_reason}</p>
          )}
        </section>
      ) : null}

      <p className={styles.footnote}>{t("footnote")}</p>

      <BottomSheet open={manage} onClose={() => setManage(false)} label={t("manage")}>
        <h2 className={styles.sheetTitle}>{t("manage")}</h2>
        {machines.length === 0 ? <p className={styles.hint}>{t("none_saved")}</p> : null}
        <GroupedList label={t("saved")}>
          {machines.map((m) => (
            <ListRow
              key={m.id}
              title={m.name}
              subtitle={`${m.host}:${m.port}`}
              trailing={
                <PillButton label={t("forget", { name: m.name })} variant="ghost" onPress={() => void forget(m.id)} />
              }
            />
          ))}
        </GroupedList>
        <PillRow>
          <PillButton label={t("done")} onPress={() => setManage(false)} />
        </PillRow>
      </BottomSheet>
    </Screen>
  );
}

/** One saved machine: its live counts while it is reachable, "last seen" when it is not. */
function SavedMachine({ machine, onOpen }: { machine: Saved; onOpen: () => void }) {
  const { t } = useTranslation("pair");
  const { t: tShell } = useTranslation("shell");
  const status = useConnectionStatus(machine.id);
  const inbox = useInbox(machine.id);
  const now = useNow();

  const counts = inbox.feed?.summary;
  const state = status?.state ?? "connecting";
  let glyph: StatusGlyphState = "idle";
  let line: string;
  if (state === "connected") {
    if (counts) {
      glyph = counts.needsYou > 0 ? "needs-you" : counts.running > 0 ? "running" : "idle";
      line = t("counts", { running: counts.running, needs: counts.needsYou });
    } else {
      line = t("connected");
    }
  } else if (state === "connecting") {
    line = t("connecting");
  } else if (state === "auth_failed") {
    glyph = "stopped";
    line = t("auth_failed");
  } else {
    glyph = "sleeping";
    const seen = inbox.updatedAt ?? status?.last_data_at ?? null;
    line = seen === null ? t("unreachable") : t("asleep_last_seen", { when: longAgo(tShell, seen, now) });
  }

  return (
    <ListRow
      leading={<StatusGlyph state={glyph} size="lg" />}
      title={machine.name}
      subtitle={line}
      trailing={<Icon name="chevron-right" size={16} />}
      onPress={onOpen}
    />
  );
}
