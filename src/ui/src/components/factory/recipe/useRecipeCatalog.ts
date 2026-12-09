import { useEffect, useMemo, useState } from "react";
import { useAppStore } from "../../../stores/useAppStore";
import { listFactoryBuiltinBriefs, listSlashCommands } from "../../../services/tauri";
import { factoryErrorMessage } from "../../../utils/factoryError";

export interface RecipeCatalog {
  /** Built-in brief names core accepts, from `list_factory_builtin_briefs`. */
  builtins: string[];
  /**
   * Skills and slash commands an agent could use in the repository, from the
   * composer's own discovery (project skills included). Claudette's native
   * commands are not offered: they are not something an agent loads.
   */
  skills: string[];
  /** Why the lists could not be read, if they could not. */
  error: string | null;
}

/** The names the prompt pickers offer for `repositoryId` (or user-level ones without one). */
export function useRecipeCatalog(repositoryId: string | null): RecipeCatalog {
  const repoPath = useAppStore((s) =>
    repositoryId ? (s.repositories.find((r) => r.id === repositoryId)?.path ?? null) : null,
  );
  const [builtins, setBuiltins] = useState<string[]>([]);
  const [skills, setSkills] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    listFactoryBuiltinBriefs()
      .then((names) => {
        if (!cancelled) setBuiltins(names);
      })
      .catch((err) => {
        if (!cancelled) setError(factoryErrorMessage(err));
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    let cancelled = false;
    listSlashCommands(repoPath ?? undefined)
      .then((list) => {
        if (cancelled) return;
        const names = new Set(list.filter((c) => c.source !== "builtin").map((c) => c.name));
        setSkills([...names].sort((a, b) => a.localeCompare(b)));
      })
      .catch((err) => {
        if (!cancelled) setError(factoryErrorMessage(err));
      });
    return () => {
      cancelled = true;
    };
  }, [repoPath]);

  return useMemo(() => ({ builtins, skills, error }), [builtins, skills, error]);
}
