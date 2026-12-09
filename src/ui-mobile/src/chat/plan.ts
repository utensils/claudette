// A plan, as the phone shows it: numbered steps, counts and a risk callout.
// The host sends the plan as markdown text (ExitPlanMode's `plan`), so every
// number here is derived from that text by heuristics; none is a host fact.

export interface PlanStep {
  title: string;
  detail: string | null;
}

export type PlanRisk = "migration" | "destructive" | "secrets" | "production";

export interface ParsedPlan {
  /** Text before the first step, if any. */
  intro: string | null;
  steps: PlanStep[];
  /** Distinct file paths named in code spans. */
  files: number;
  /** Steps that mention a migration (at least 1 when the plan mentions one at all). */
  migrations: number;
  risks: PlanRisk[];
}

const NUMBERED = /^\s{0,3}\d+[.)]\s+(.*)$/;
const BULLET = /^[-*]\s+(.*)$/;
const HEADING = /^#{2,4}\s+(.*)$/;

const RISK_PATTERNS: Record<PlanRisk, RegExp> = {
  migration: /\bmigrat|alter table|create (unique )?index|drop (table|column)/i,
  destructive: /rm -rf|force[- ]push|\bdelete\b|\bdrop\b|truncate|reset --hard|\bwipe/i,
  secrets: /\bsecrets?\b|credentials?|api[_ -]?keys?|\bpasswords?\b/i,
  production: /\bproduction\b|\bprod\b|\bdeploy/i,
};

function clean(text: string): string {
  return text
    .replace(/\*\*([^*]+)\*\*/g, "$1")
    .replace(/__([^_]+)__/g, "$1")
    .replace(/`([^`]+)`/g, "$1")
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    .trim();
}

function stepsMatching(lines: string[], rule: RegExp): { intro: string[]; steps: { title: string; rest: string[] }[] } {
  const intro: string[] = [];
  const steps: { title: string; rest: string[] }[] = [];
  for (const line of lines) {
    const m = rule.exec(line);
    if (m) {
      steps.push({ title: m[1], rest: [] });
    } else if (steps.length > 0) {
      if (line.trim()) steps[steps.length - 1].rest.push(line.trim());
    } else if (line.trim() && !HEADING.test(line)) {
      intro.push(line.trim());
    }
  }
  return { intro, steps };
}

export function parsePlan(text: string): ParsedPlan {
  const lines = text.split(/\r?\n/);
  let found = stepsMatching(lines, NUMBERED);
  if (found.steps.length === 0) found = stepsMatching(lines, BULLET);
  if (found.steps.length === 0) found = stepsMatching(lines, HEADING);

  const steps: PlanStep[] = found.steps.map((s) => {
    const detail = s.rest.map((r) => clean(r.replace(/^[-*]\s+/, ""))).filter(Boolean).join(" ");
    return { title: clean(s.title), detail: detail || null };
  });

  const files = new Set<string>();
  for (const m of text.matchAll(/`([^`\s]+)`/g)) {
    const token = m[1];
    if (/^[\w@./-]+\.[A-Za-z0-9]{1,6}$/.test(token) || /^[\w@.-]+(\/[\w@.-]+)+\/?$/.test(token)) files.add(token);
  }

  const risks = (Object.keys(RISK_PATTERNS) as PlanRisk[]).filter((r) => RISK_PATTERNS[r].test(text));
  const migrationSteps = steps.filter((s) => RISK_PATTERNS.migration.test(`${s.title} ${s.detail ?? ""}`)).length;

  return {
    intro: found.intro.length > 0 ? clean(found.intro.join(" ")) : null,
    steps,
    files: files.size,
    migrations: risks.includes("migration") ? Math.max(1, migrationSteps) : 0,
    risks,
  };
}
