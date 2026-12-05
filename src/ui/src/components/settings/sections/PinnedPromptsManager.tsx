import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Plus } from "lucide-react";
import {
  type PinnedPrompt,
  type SlashCommand,
  createPinnedPrompt,
  deletePinnedPrompt,
  listSlashCommands,
  reorderPinnedPrompts,
  updatePinnedPrompt,
} from "../../../services/tauri";
import { useAppStore } from "../../../stores/useAppStore";
import { EMPTY_PINNED_PROMPTS } from "../../../stores/slices/pinnedPromptsSlice";
import { useSettingsOverlay } from "../../../hooks/useSettingsOverlay";
import { Button } from "../../ui";
import { PinnedPromptEditor, type EditorScope } from "./PinnedPromptEditor";
import { PinnedPromptList, promptSummary } from "./PinnedPromptList";
import {
  EMPTY_FIELDS,
  buildPinnedList,
  duplicateName,
  fieldsOf,
  launchOf,
  moveWithinScope,
  overridesOf,
  type PromptFields,
} from "./pinnedPromptModel";
import styles from "./PinnedPromptsManager.module.css";

export type PinnedPromptScope =
  | { kind: "global" }
  | { kind: "repo"; repoId: string };

interface PinnedPromptsManagerProps {
  scope: PinnedPromptScope;
  projectPath?: string;
  /**
   * In repository scope, also list (and allow creating) prompts available in
   * all repositories. Without it the manager shows only this repository's
   * prompts, as the repository page does.
   */
  includeGlobals?: boolean;
}

/**
 * Two panes: the prompt list in composer order, and an editor for the
 * selected prompt. Owns persistence; the list and editor are presentational.
 */
export function PinnedPromptsManager({ scope, projectPath, includeGlobals = false }: PinnedPromptsManagerProps) {
  const { t } = useTranslation("settings");
  const repoId: string | null = scope.kind === "repo" ? scope.repoId : null;
  const withGlobals = repoId === null || includeGlobals;

  const [slashCommands, setSlashCommands] = useState<SlashCommand[]>([]);
  useEffect(() => {
    let cancelled = false;
    listSlashCommands(projectPath ?? undefined)
      .then((cmds) => {
        if (!cancelled) setSlashCommands(cmds);
      })
      .catch((e) => console.error("Failed to load slash commands:", e));
    return () => {
      cancelled = true;
    };
  }, [projectPath]);

  const repoPrompts: readonly PinnedPrompt[] = useAppStore((s) =>
    repoId ? (s.repoPinnedPrompts[repoId] ?? EMPTY_PINNED_PROMPTS) : EMPTY_PINNED_PROMPTS,
  );
  const globalPrompts: readonly PinnedPrompt[] = useAppStore((s) => s.globalPinnedPrompts);
  const repoName = useAppStore((s) =>
    repoId ? ((s.repositories ?? []).find((r) => r.id === repoId)?.name ?? null) : null,
  );
  const setGlobal = useAppStore((s) => s.setGlobalPinnedPrompts);
  const setForRepo = useAppStore((s) => s.setRepoPinnedPrompts);
  const upsertPrompt = useAppStore((s) => s.upsertPinnedPrompt);
  const removePromptById = useAppStore((s) => s.removePinnedPromptById);
  const loadGlobals = useAppStore((s) => s.loadGlobalPinnedPrompts);
  const loadRepo = useAppStore((s) => s.loadRepoPinnedPrompts);

  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        if (withGlobals) await loadGlobals();
        if (repoId !== null) await loadRepo(repoId);
      } catch (e) {
        if (!cancelled) console.error("Failed to load pinned prompts:", e);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [repoId, withGlobals, loadGlobals, loadRepo]);

  // Repo-only mode shows no globals at all; global-only mode no repo prompts.
  const visibleGlobals = withGlobals ? globalPrompts : EMPTY_PINNED_PROMPTS;
  const entries = useMemo(
    () => buildPinnedList(repoPrompts, visibleGlobals, repoId),
    [repoPrompts, visibleGlobals, repoId],
  );

  const promptsOf = useCallback(
    (s: EditorScope): readonly PinnedPrompt[] => (s === "repo" ? repoPrompts : globalPrompts),
    [repoPrompts, globalPrompts],
  );
  const repoIdOf = useCallback((s: EditorScope): string | null => (s === "repo" ? repoId : null), [repoId]);
  const writeBack = useCallback(
    (s: EditorScope, next: readonly PinnedPrompt[]) => {
      const copy = [...next];
      if (s === "repo" && repoId) setForRepo(repoId, copy);
      else setGlobal(copy);
    },
    [repoId, setForRepo, setGlobal],
  );

  const defaultScope: EditorScope = repoId ? "repo" : "global";
  const [selected, setSelected] = useState<number | "draft" | null>(null);
  // A prompt being written. It keeps one editor for its whole life: once the
  // create resolves, `createdId` is set and the same editor carries on as a
  // saved prompt, so nothing typed or clicked in the meantime is lost.
  const [draft, setDraft] = useState<{
    key: string;
    scope: EditorScope;
    name: string;
    createdId: number | null;
  } | null>(null);
  const draftCreatedId = useRef<number | null>(null);
  const draftSeq = useRef(0);

  const draftActive =
    draft !== null && (selected === "draft" || (draft.createdId !== null && selected === draft.createdId));
  const selectedEntry =
    typeof selected === "number" && !(draft && draft.createdId === selected)
      ? (entries.find((e) => e.prompt.id === selected) ?? null)
      : null;
  // Fall back to the first prompt when nothing (or something deleted) is selected.
  const fallbackEntry = !draftActive && !selectedEntry && selected !== "draft" ? (entries[0] ?? null) : null;
  const effectiveEntry = selectedEntry ?? fallbackEntry;
  const draftEntry = draft?.createdId != null ? (entries.find((e) => e.prompt.id === draft.createdId) ?? null) : null;

  useSettingsOverlay(draftActive && draft?.createdId === null);

  const namesInScope = useCallback(
    (s: EditorScope, exceptId: number | null): Set<string> =>
      new Set(
        promptsOf(s)
          .filter((p) => p.id !== exceptId)
          .map((p) => p.display_name),
      ),
    [promptsOf],
  );

  const startDraft = () => {
    draftCreatedId.current = null;
    draftSeq.current += 1;
    setDraft({ key: `draft-${draftSeq.current}`, scope: defaultScope, name: "", createdId: null });
    setSelected("draft");
  };

  const select = (id: number) => {
    if (draft && draft.createdId !== id) setDraft(null);
    setSelected(id);
  };

  const create = useCallback(
    async (s: EditorScope, f: PromptFields): Promise<PinnedPrompt | string> => {
      try {
        const saved = await createPinnedPrompt(
          repoIdOf(s),
          f.display_name.trim(),
          f.prompt,
          f.auto_send,
          overridesOf(f),
          launchOf(f),
        );
        upsertPrompt(saved);
        return saved;
      } catch (e) {
        return e instanceof Error ? e.message : String(e);
      }
    },
    [repoIdOf, upsertPrompt],
  );

  const saveExisting = useCallback(
    async (id: number, f: PromptFields): Promise<string | null> => {
      try {
        const saved = await updatePinnedPrompt(
          id,
          f.display_name.trim(),
          f.prompt,
          f.auto_send,
          overridesOf(f),
          launchOf(f),
        );
        upsertPrompt(saved);
        return null;
      } catch (e) {
        return e instanceof Error ? e.message : String(e);
      }
    },
    [upsertPrompt],
  );

  const draftScopeRef = useRef(draft?.scope ?? defaultScope);
  draftScopeRef.current = draft?.scope ?? defaultScope;

  // The editor serialises calls, so this never overlaps itself: the first call
  // creates, every later one updates the prompt that call created.
  const saveDraft = useCallback(
    async (f: PromptFields): Promise<string | null> => {
      setDraft((d) => (d ? { ...d, name: f.display_name } : d));
      if (draftCreatedId.current !== null) return saveExisting(draftCreatedId.current, f);
      const result = await create(draftScopeRef.current, f);
      if (typeof result === "string") return result;
      draftCreatedId.current = result.id;
      setDraft((d) => (d ? { ...d, createdId: result.id } : d));
      // Follow the new prompt only if the user is still looking at the draft.
      setSelected((cur) => (cur === "draft" ? result.id : cur));
      return null;
    },
    [create, saveExisting],
  );

  const handleDelete = useCallback(
    async (entryScope: EditorScope, prompt: PinnedPrompt) => {
      const previous = promptsOf(entryScope);
      writeBack(
        entryScope,
        previous.filter((p) => p.id !== prompt.id),
      );
      try {
        await deletePinnedPrompt(prompt.id);
        removePromptById(prompt.id);
        setSelected(null);
        setDraft(null);
      } catch (e) {
        console.error("Failed to delete pinned prompt:", e);
        writeBack(entryScope, previous);
      }
    },
    [promptsOf, writeBack, removePromptById],
  );

  const reorder = useCallback(
    async (entryScope: EditorScope, id: number, toIndex: number) => {
      const previous = promptsOf(entryScope);
      const next = moveWithinScope(previous, id, toIndex);
      if (!next) return;
      writeBack(entryScope, next);
      try {
        await reorderPinnedPrompts(
          repoIdOf(entryScope),
          next.map((p) => p.id),
        );
      } catch (e) {
        console.error("Failed to reorder pinned prompts:", e);
        writeBack(entryScope, previous);
      }
    },
    [promptsOf, writeBack, repoIdOf],
  );

  const handleMove = (id: number, direction: -1 | 1) => {
    const entry = entries.find((e) => e.prompt.id === id);
    if (!entry) return;
    // Step over visible neighbours only: a global prompt hidden by a same-named
    // repository prompt must not absorb the move.
    const visible = entries.filter((e) => e.scope === entry.scope && !e.shadowed);
    const neighbour = visible[visible.findIndex((e) => e.prompt.id === id) + direction];
    if (!neighbour) return;
    const to = promptsOf(entry.scope).findIndex((p) => p.id === neighbour.prompt.id);
    if (to >= 0) void reorder(entry.scope, id, to);
  };

  const handleDrop = (dragId: number, targetId: number) => {
    const entry = entries.find((e) => e.prompt.id === dragId);
    if (!entry) return;
    const to = promptsOf(entry.scope).findIndex((p) => p.id === targetId);
    if (to >= 0) void reorder(entry.scope, dragId, to);
  };

  const handleDuplicate = async (entryScope: EditorScope, prompt: PinnedPrompt) => {
    const name = duplicateName(prompt.display_name, namesInScope(entryScope, null), (n) =>
      t("pinned_prompts_copy_suffix", { name: n }),
    );
    const result = await create(entryScope, { ...fieldsOf(prompt), display_name: name });
    if (typeof result !== "string") select(result.id);
    else console.error("Failed to duplicate pinned prompt:", result);
  };

  const repoLabel = repoName ?? "";
  const scopeLabel = (s: EditorScope) =>
    s === "repo" ? t("pinned_prompts_available_repo_only", { repo: repoLabel }) : t("pinned_prompts_head_global");

  const draftScopeOptions: { value: EditorScope; label: string }[] =
    repoId && includeGlobals
      ? [
          { value: "repo", label: scopeLabel("repo") },
          { value: "global", label: scopeLabel("global") },
        ]
      : [{ value: defaultScope, label: scopeLabel(defaultScope) }];

  const listSelectedId = draftActive
    ? (draftEntry?.prompt.id ?? null)
    : (effectiveEntry?.prompt.id ?? null);
  const draftScope = draft?.scope ?? defaultScope;

  return (
    <div className={styles.page}>
      <div className={styles.listPane}>
        <Button variant="secondary" icon={<Plus size={14} />} onClick={startDraft}>
          {t("pinned_prompts_new")}
        </Button>
        {entries.length === 0 && !draftActive ? (
          <div className={styles.empty}>{t("pinned_prompts_empty")}</div>
        ) : (
          <PinnedPromptList
            entries={entries}
            hasRepoScope={repoId !== null && includeGlobals}
            repoName={repoName}
            selectedId={listSelectedId}
            draft={
              draftActive && !draftEntry && draft
                ? { selected: true, name: draft.name, onSelect: () => setSelected("draft") }
                : null
            }
            onSelect={select}
            onMove={handleMove}
            onDrop={handleDrop}
          />
        )}
      </div>

      <div className={styles.editorPane}>
        {draftActive && draft ? (
          <PinnedPromptEditor
            key={draft.key}
            mode={draftEntry ? "saved" : "draft"}
            initial={draftEntry ? fieldsOf(draftEntry.prompt) : EMPTY_FIELDS}
            takenNames={namesInScope(draftScope, draft.createdId)}
            slashCommands={slashCommands}
            summary={draftEntry ? promptSummary(draftEntry.prompt, t) : t("pinned_prompts_draft_row")}
            scope={draftScope}
            scopeOptions={draftScopeOptions}
            onScopeChange={(next) => setDraft((d) => (d ? { ...d, scope: next } : d))}
            onSave={saveDraft}
            onDelete={() => {
              if (draftEntry) void handleDelete(draftEntry.scope, draftEntry.prompt);
              else {
                setDraft(null);
                setSelected(null);
              }
            }}
            onDuplicate={draftEntry ? () => void handleDuplicate(draftEntry.scope, draftEntry.prompt) : undefined}
            onDiscard={() => {
              setDraft(null);
              setSelected(null);
            }}
          />
        ) : effectiveEntry ? (
          <PinnedPromptEditor
            key={effectiveEntry.prompt.id}
            mode="saved"
            initial={fieldsOf(effectiveEntry.prompt)}
            takenNames={namesInScope(effectiveEntry.scope, effectiveEntry.prompt.id)}
            slashCommands={slashCommands}
            summary={promptSummary(effectiveEntry.prompt, t)}
            scope={effectiveEntry.scope}
            scopeOptions={[{ value: effectiveEntry.scope, label: scopeLabel(effectiveEntry.scope) }]}
            onSave={(f) => saveExisting(effectiveEntry.prompt.id, f)}
            onDelete={() => void handleDelete(effectiveEntry.scope, effectiveEntry.prompt)}
            onDuplicate={() => void handleDuplicate(effectiveEntry.scope, effectiveEntry.prompt)}
          />
        ) : (
          <div className={styles.empty}>{t("pinned_prompts_select_prompt")}</div>
        )}
      </div>
    </div>
  );
}

interface InheritedGlobalsListProps {
  globals: PinnedPrompt[];
  repoNames: Set<string>;
}

export function InheritedGlobalsList({ globals, repoNames }: InheritedGlobalsListProps) {
  const { t } = useTranslation("settings");
  if (globals.length === 0) return null;
  return (
    <div>
      <div className={styles.inheritedHeading}>{t("pinned_prompts_inherited_label")}</div>
      {globals.map((g) => {
        const overridden = repoNames.has(g.display_name);
        return (
          <div key={g.id} className={styles.inheritedRow}>
            <span className={styles.inheritedName}>{g.display_name}</span>
            <span className={styles.inheritedPrompt}>{g.prompt}</span>
            {overridden && <span className={styles.overriddenBadge}>{t("pinned_prompts_overridden_badge")}</span>}
          </div>
        );
      })}
    </div>
  );
}
