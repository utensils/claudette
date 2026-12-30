import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import type { RelayGrantScope, RelayGrantTarget, RelayRole } from "../../types/relay";
import { SegmentedControl } from "../ui";
import { clampRole, rolesForScope } from "./peopleModel";
import styles from "./People.module.css";

type ScopeKind = RelayGrantScope["kind"];

function hasTarget(scope: RelayGrantScope, target: RelayGrantTarget): boolean {
  return (
    scope.kind === "targets" &&
    scope.targets.some((t) => t.kind === target.kind && t.id === target.id)
  );
}

function toggleTarget(scope: RelayGrantScope, target: RelayGrantTarget): RelayGrantScope {
  const targets = scope.kind === "targets" ? scope.targets : [];
  return {
    kind: "targets",
    targets: hasTarget(scope, target)
      ? targets.filter((t) => !(t.kind === target.kind && t.id === target.id))
      : [...targets, target],
  };
}

/**
 * What a person may reach on this machine and with which role. Whole
 * machine is its own explicit choice (D65). Chosen workspaces or
 * repositories offer Viewer only, with the reason shown (D67); the core
 * refuses anything higher too.
 */
export function ScopeRolePicker({
  scope,
  role,
  onChange,
}: {
  scope: RelayGrantScope;
  role: RelayRole;
  onChange: (scope: RelayGrantScope, role: RelayRole) => void;
}) {
  const { t } = useTranslation("sidebar");
  const repositories = useAppStore((s) => s.repositories).filter((r) => !r.remote_connection_id);
  const workspaces = useAppStore((s) => s.workspaces).filter(
    (w) => !w.remote_connection_id && w.status === "Active",
  );
  const set = (next: RelayGrantScope) => onChange(next, clampRole(role, next));
  const roles = rolesForScope(scope);

  return (
    <div className={styles.stack}>
      <div className={styles.fieldLabel} id="people-scope-label">
        {t("people_scope")}
      </div>
      <SegmentedControl<ScopeKind>
        aria-labelledby="people-scope-label"
        size="sm"
        value={scope.kind}
        onChange={(kind) =>
          set(kind === "whole_machine" ? { kind } : { kind: "targets", targets: [] })
        }
        options={[
          { value: "targets", label: t("people_scope_targets") },
          { value: "whole_machine", label: t("people_scope_machine") },
        ]}
      />
      {scope.kind === "targets" ? (
        <div className={styles.targets} data-testid="people-targets">
          {repositories.length === 0 && workspaces.length === 0 && (
            <div className={styles.hint}>{t("people_scope_none")}</div>
          )}
          {repositories.map((r) => {
            const target: RelayGrantTarget = { kind: "repository", id: r.id };
            return (
              <label key={`r-${r.id}`} className={styles.targetRow}>
                <input
                  type="checkbox"
                  checked={hasTarget(scope, target)}
                  onChange={() => set(toggleTarget(scope, target))}
                />
                {t("people_scope_repo", { name: r.name })}
              </label>
            );
          })}
          {workspaces.map((w) => {
            const target: RelayGrantTarget = { kind: "workspace", id: w.id };
            return (
              <label key={`w-${w.id}`} className={styles.targetRow}>
                <input
                  type="checkbox"
                  checked={hasTarget(scope, target)}
                  onChange={() => set(toggleTarget(scope, target))}
                />
                {t("people_scope_workspace", { name: w.name })}
              </label>
            );
          })}
        </div>
      ) : (
        <div className={styles.hint}>{t("people_scope_machine_hint")}</div>
      )}
      <label className={styles.fieldLabel} htmlFor="people-role">
        {t("people_role")}
      </label>
      <select
        id="people-role"
        className={styles.select}
        value={role}
        onChange={(e) => onChange(scope, clampRole(e.target.value as RelayRole, scope))}
        data-testid="people-role"
      >
        {roles.map((r) => (
          <option key={r} value={r}>
            {t(`people_role_${r}`)}
          </option>
        ))}
      </select>
      {scope.kind === "targets" && (
        <div className={styles.hint} data-testid="people-viewer-cap">
          {t("people_viewer_cap")}
        </div>
      )}
    </div>
  );
}
