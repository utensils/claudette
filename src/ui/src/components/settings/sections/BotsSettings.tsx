import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { deleteBot, listBots, revokeRepositoryBotApproval } from "../../../services/tauri";
import { useAppStore } from "../../../stores/useAppStore";
import type { BotList, BotSource, ListedBot } from "../../../types/bots";
import type { ExportSelection } from "../../../types/bundle";
import { factoryErrorMessage } from "../../../utils/factoryError";
import { readableName } from "../../../utils/readableName";
import { BotDetailsDialog } from "../bots/BotDetailsDialog";
import { BotEditor, type BotEditing } from "../bots/BotEditor";
import { BotRow } from "../bots/BotRow";
import { draftOf, duplicateOf, hasBot, isRaised, newBot } from "../bots/botModel";
import styles from "../bots/Bots.module.css";
import { BundleExportModal } from "../bundle/BundleExportModal";
import { botRow } from "../bundle/exportRows";
import { BundleImportModal } from "../bundle/BundleImportModal";
import settings from "../Settings.module.css";
import { Button, LoadingLabel, Surface } from "../../ui";

/** A list together with the repository it was read for. */
interface Loaded {
  repositoryId: string | null;
  list: BotList;
}

const rowKey = (b: ListedBot) => `${b.source}:${b.handle}`;

/** The row whose details are open. Rows can share a key when one is an unusable duplicate, so `nth` tells those apart. */
interface OpenDetails {
  key: string;
  nth: number;
}

/**
 * Settings, "Bots": the owner's own bots, which can be changed here, and the
 * built-in and repository ones, which can only be read, copied and (for a
 * repository's) approved.
 */
export function BotsSettings() {
  const { t } = useTranslation("settings");
  const id = useId();
  const allRepositories = useAppStore((s) => s.repositories);
  // A paired server's repositories are not on this machine, so their bots cannot be read here.
  const repositories = useMemo(() => allRepositories.filter((r) => !r.remote_connection_id), [allRepositories]);
  const activeRepositoryId = useAppStore(
    (s) => s.workspaces.find((w) => w.id === s.selectedWorkspaceId)?.repository_id ?? null,
  );
  const [picked, setPicked] = useState<string | null>(null);
  const repository =
    repositories.find((r) => r.id === (picked ?? activeRepositoryId)) ?? repositories[0] ?? null;
  const repositoryId = repository?.id ?? null;

  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [status, setStatus] = useState("");
  const [editing, setEditing] = useState<BotEditing | null>(null);
  const [details, setDetails] = useState<OpenDetails | null>(null);
  const [exportInitial, setExportInitial] = useState<ExportSelection | null>(null);
  const [importOpen, setImportOpen] = useState(false);
  const page = useRef<HTMLDivElement>(null);
  /** Selector to focus once the list is on screen again. */
  const focusNext = useRef<string | null>(null);
  /** The form on screen, for a save that finishes after it was closed. */
  const form = useRef<BotEditing | null>(null);
  const latest = useRef<Promise<string | null> | null>(null);
  /** A bot asked for while another draft was open. */
  const [held, setHeld] = useState<string | null>(null);

  const showForm = (next: BotEditing | null) => {
    form.current = next;
    setHeld(null);
    setEditing(next);
  };

  /** Read the bots. Resolves to what went wrong, or `null`; a read that was overtaken answers with the newer one's result. */
  const load = useCallback(() => {
    const read = async (): Promise<string | null> => {
      let list: BotList | null = null;
      let failure: string | null = null;
      try {
        list = await listBots(repositoryId);
      } catch (err) {
        failure = t("bots_load_failed", { message: factoryErrorMessage(err) });
      }
      if (latest.current !== mine) return latest.current;
      if (list) setLoaded({ repositoryId, list });
      setError(failure);
      return failure;
    };
    const mine = read();
    latest.current = mine;
    return mine;
  }, [repositoryId, t]);

  useEffect(() => {
    void load();
    return () => {
      latest.current = null;
    };
  }, [load]);

  // The Workflows page asks for a new bot a step names and nobody has.
  const requested = useAppStore((s) => s.newBotRequest);
  const clearRequested = useAppStore((s) => s.clearNewBotRequest);
  useEffect(() => {
    if (requested === null) return;
    clearRequested();
    const { handle, edits } = requested;
    // A draft already open is not replaced: say why nothing else opened.
    if (form.current) {
      setHeld(handle);
      return;
    }
    const draft = { ...newBot(), handle, name: readableName(handle) };
    showForm({ original: null, draft: edits ? { ...draft, permission: "standard" } : draft });
  }, [requested, clearRequested]);

  useEffect(() => {
    if (editing || !focusNext.current) return;
    page.current?.querySelector<HTMLElement>(focusNext.current)?.focus();
    focusNext.current = null;
  });

  // Rows of another repository must never be acted on under this one's id.
  const current = loaded?.repositoryId === repositoryId ? loaded.list : null;
  const bots = current?.bots ?? [];
  const from = (source: BotSource) => bots.filter((b) => b.source === source);
  const handles = (source: BotSource) => from(source).map((b) => b.handle);

  const act = async (run: () => Promise<void>, done: string) => {
    setError(null);
    setStatus("");
    try {
      await run();
    } catch (err) {
      setError(factoryErrorMessage(err));
      return;
    }
    if ((await load()) === null) setStatus(done);
  };

  const closeEditor = (focus: string) => {
    focusNext.current = focus;
    showForm(null);
  };

  if (editing) {
    return (
      <>
        {held !== null && (
          <p role="alert" className={styles.fieldError}>
            {t("bots_finish_first", { handle: held })}
          </p>
        )}
        <BotEditor
          editing={editing}
          appHandles={handles("app")}
          builtinHandles={handles("builtin")}
          onSaved={(handle, warnings) => {
            setStatus(t("bots_saved", { handle }));
            // Close only once the list has the bot, so focus can land on its row.
            return load().then(() => {
              if (warnings.length > 0 || form.current !== editing) return;
              closeEditor(`[data-bot="app:${CSS.escape(handle)}"] [data-field="edit"]`);
            });
          }}
          onClose={() => closeEditor('[data-field="new"]')}
        />
      </>
    );
  }

  // WebKit does not focus a clicked button, so the dialog cannot tell what opened it.
  const closeDetails = () => {
    if (details) focusNext.current = `[data-bot="${CSS.escape(details.key)}"] [data-field="details"]`;
    setDetails(null);
  };

  const nameOf = (b: ListedBot) => b.bot?.name || b.handle;
  const sharing = (key: string) => bots.filter((b) => rowKey(b) === key);
  const nthOf = (b: ListedBot) => sharing(rowKey(b)).indexOf(b);
  const row = (b: ListedBot) => (
    <BotRow
      key={`${rowKey(b)}:${nthOf(b)}`}
      listed={b}
      onEdit={() => {
        if (!hasBot(b)) return;
        setStatus("");
        showForm({ original: b.handle, draft: draftOf(b.bot), showProblems: b.issues.length > 0 });
      }}
      onDuplicate={() => {
        if (!hasBot(b)) return;
        setStatus("");
        const name = b.bot.name ? t("bots_copy_name", { name: b.bot.name }) : "";
        showForm({
          original: null,
          draft: duplicateOf(
            b,
            name,
            bots.map((other) => other.handle),
          ),
          accessLowered: b.source === "repository" && isRaised(b.bot.permission),
        });
      }}
      onDetails={() => setDetails({ key: rowKey(b), nth: nthOf(b) })}
      onExport={
        hasBot(b)
          ? () => setExportInitial({ bots: [botRow(bots, b)], repository_id: repositoryId })
          : undefined
      }
      onDelete={() => {
        focusNext.current = null;
        void act(() => deleteBot(b.handle), t("bots_deleted", { name: nameOf(b) })).then(() =>
          page.current?.querySelector<HTMLElement>('[data-field="new"]')?.focus(),
        );
      }}
      onRevoke={() => {
        if (!repositoryId) return;
        const key = CSS.escape(rowKey(b));
        void act(
          () => revokeRepositoryBotApproval(repositoryId, b.handle),
          t("bots_revoked", { name: nameOf(b) }),
        ).then(() => page.current?.querySelector<HTMLElement>(`[data-bot="${key}"] [data-field="details"]`)?.focus());
      }}
    />
  );
  const group = (source: BotSource, empty: string) => {
    const rows = from(source);
    if (rows.length === 0) return <p className={styles.hint}>{empty}</p>;
    return (
      <Surface as="ul" className={styles.list}>
        {rows.map(row)}
      </Surface>
    );
  };

  const open = details ? sharing(details.key)[details.nth] : undefined;

  return (
    <div ref={page} className={styles.page}>
      <header className={styles.groupHead}>
        <div>
          <h2 className={settings.sectionTitle}>{t("bots_title")}</h2>
          <p className={settings.sectionDescription}>{t("bots_description")}</p>
        </div>
        <div className={styles.foot}>
          <Button size="sm" data-field="bots.import" onClick={() => setImportOpen(true)}>
            {t("bundle_import", "Import")}
          </Button>
          <Button
            size="sm"
            data-field="bots.export"
            onClick={() =>
              setExportInitial({
                bots: from("app")
                  .filter(hasBot)
                  .map((b) => botRow(bots, b)),
                repository_id: repositoryId,
              })
            }
          >
            {t("bundle_export", "Export")}
          </Button>
        </div>
      </header>
      <p role="status" className={styles.status}>
        {status}
      </p>
      {error && (
        <div className={styles.foot}>
          <span role="alert" className={styles.fieldError}>
            {error}
          </span>
          <Button size="sm" data-field="retry" onClick={() => void load()}>
            {t("bots_reload")}
          </Button>
        </div>
      )}
      {!current && !error && <LoadingLabel />}

      {current && (
        <>
          <section className={styles.group} aria-labelledby={`${id}-app`}>
            <div className={styles.groupHead}>
              <h3 id={`${id}-app`} className={styles.groupTitle}>
                {t("bots_group_app")}
              </h3>
              <Button
                size="sm"
                variant="primary"
                data-field="new"
                onClick={() => {
                  setStatus("");
                  showForm({ original: null, draft: newBot() });
                }}
              >
                {t("bots_new")}
              </Button>
            </div>
            {group("app", t("bots_none_app"))}
          </section>

          <section className={styles.group} aria-labelledby={`${id}-builtin`}>
            <h3 id={`${id}-builtin`} className={styles.groupTitle}>
              {t("bots_group_builtin")}
            </h3>
            <p className={styles.hint}>{t("bots_group_builtin_hint")}</p>
            {group("builtin", "")}
          </section>
        </>
      )}

      {repository && (
        <section className={styles.group} aria-labelledby={`${id}-repo`}>
          <h3 id={`${id}-repo`} className={styles.groupTitle}>
            {t("bots_group_repository")}
          </h3>
          <p className={styles.hint}>{t("bots_group_repository_hint")}</p>
          <div className={styles.foot}>
            <label className={styles.label} htmlFor={`${id}-pick`}>
              {t("bots_repository")}
            </label>
            <select
              id={`${id}-pick`}
              className={styles.repoSelect}
              data-field="repository"
              value={repository.id}
              onChange={(e) => {
                setStatus("");
                setError(null);
                setPicked(e.target.value);
              }}
            >
              {repositories.map((r) => (
                <option key={r.id} value={r.id}>
                  {r.name}
                </option>
              ))}
            </select>
            <Button
              size="sm"
              data-field="reload"
              onClick={() => {
                setStatus("");
                void load();
              }}
            >
              {t("bots_reload")}
            </Button>
          </div>
          {current?.repository_problem ? (
            <p role="alert" className={styles.fieldError}>
              {t("bots_repository_problem", { message: current.repository_problem })}
            </p>
          ) : (
            current && group("repository", t("bots_none_repository"))
          )}
        </section>
      )}

      {open && hasBot(open) && (
        <BotDetailsDialog
          listed={open}
          onClose={closeDetails}
          approve={
            open.source === "repository" && open.fingerprint && !open.shadowed_by && repository
              ? {
                  repositoryId: repository.id,
                  repositoryName: repository.name,
                  fingerprint: open.fingerprint,
                  onApproved: () => {
                    closeDetails();
                    setError(null);
                    void load().then((failure) => {
                      if (failure === null) setStatus(t("bots_approved", { name: nameOf(open) }));
                    });
                  },
                  onChanged: load,
                }
              : undefined
          }
        />
      )}

      {exportInitial && (
        <BundleExportModal
          initialSelection={exportInitial}
          onClose={() => setExportInitial(null)}
        />
      )}

      {importOpen && (
        <BundleImportModal
          onClose={() => setImportOpen(false)}
          onImported={() => {
            void load();
            setStatus(t("bundle_import_done", "Imported items updated."));
          }}
        />
      )}
    </div>
  );
}
