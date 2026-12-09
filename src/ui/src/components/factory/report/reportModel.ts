// Pure narrowing of a run's stored report (`FactoryRun.report`, arbitrary
// JSON) into what the task drawer shows. Nothing here trusts the shape: a
// report written by an older build, or by an agent that left fields out,
// still yields whatever it does carry. No React, no IPC.
import {
  FINDING_PRIORITIES,
  type DroppedFinding,
  type FindingPriority,
  type ReviewVerdict,
} from "../../../types/factory";

export interface CheckView {
  command: string;
  /** `null` when the report does not say. */
  passed: boolean | null;
  summary: string;
}

export interface WorkerReportView {
  kind: "worker";
  checks: CheckView[];
  unverified: string[];
  decisions: string[];
}

export interface FindingView {
  path: string;
  line: number | null;
  scenario: string;
  fix: string;
  priority: FindingPriority | null;
  category: string | null;
  raisedBy: string[];
  sources: string[];
}

export interface ReviewReportView {
  kind: "review";
  verdict: ReviewVerdict | null;
  blocking: FindingView[];
  nits: string[];
  risksChecked: { risk: string; status: string }[];
  dropped: DroppedFinding[];
}

export type ReportView = WorkerReportView | ReviewReportView;

type Json = Record<string, unknown>;

const isObject = (v: unknown): v is Json => !!v && typeof v === "object" && !Array.isArray(v);
const text = (v: unknown): string => (typeof v === "string" ? v.trim() : "");
const list = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);
const strings = (v: unknown): string[] => list(v).map(text).filter((s) => s !== "");

function priority(v: unknown): FindingPriority | null {
  const p = text(v).toUpperCase();
  return (FINDING_PRIORITIES as readonly string[]).includes(p) ? (p as FindingPriority) : null;
}

function finding(v: unknown): FindingView | null {
  if (!isObject(v)) return null;
  const view: FindingView = {
    path: text(v.path),
    line: typeof v.line === "number" && Number.isFinite(v.line) ? v.line : null,
    scenario: text(v.scenario),
    fix: text(v.fix),
    priority: priority(v.priority),
    category: text(v.category) || null,
    raisedBy: strings(v.raisedBy),
    sources: strings(v.sources),
  };
  // A finding with no text at all says nothing; one with only a path still does.
  return view.path || view.scenario || view.fix ? view : null;
}

function check(v: unknown): CheckView | null {
  if (!isObject(v)) return null;
  const view: CheckView = {
    command: text(v.command),
    passed: typeof v.passed === "boolean" ? v.passed : null,
    summary: text(v.summary),
  };
  return view.command || view.summary ? view : null;
}

function risk(v: unknown): { risk: string; status: string } | null {
  if (!isObject(v)) return null;
  const view = { risk: text(v.risk), status: text(v.status) };
  return view.risk ? view : null;
}

function dropped(v: unknown): DroppedFinding | null {
  if (!isObject(v)) return null;
  const view = { source: text(v.source), reason: text(v.reason) };
  return view.source || view.reason ? view : null;
}

/**
 * Finding `n` (from 1) of a stored reviewer report, counted as core counts
 * when it stamps finding ids: by position in `blocking`, whatever the entry holds.
 */
export function findingAt(report: unknown, n: number): FindingView | null {
  if (!isObject(report) || !Number.isInteger(n) || n < 1) return null;
  return finding(list(report.blocking)[n - 1]);
}

const present = <T,>(v: T | null): v is T => v !== null;

/**
 * The evidence in a stored report. A report with a `verdict` or a `blocking`
 * list is a reviewer's (or a consolidated one); one with `checks`,
 * `unverified` or `decisions` is a worker's. Anything else is `null`.
 */
export function parseReport(report: unknown): ReportView | null {
  if (!isObject(report)) return null;
  if ("verdict" in report || Array.isArray(report.blocking)) {
    return {
      kind: "review",
      verdict:
        report.verdict === "approve" || report.verdict === "changes_requested" ? report.verdict : null,
      blocking: list(report.blocking).map(finding).filter(present),
      nits: strings(report.nits),
      risksChecked: list(report.risksChecked).map(risk).filter(present),
      dropped: list(report.dropped).map(dropped).filter(present),
    };
  }
  if ("checks" in report || "unverified" in report || "decisions" in report) {
    return {
      kind: "worker",
      checks: list(report.checks).map(check).filter(present),
      unverified: strings(report.unverified),
      decisions: strings(report.decisions),
    };
  }
  return null;
}

/** Whether a report has anything to show beyond its summary. */
export function hasDetails(view: ReportView | null): view is ReportView {
  if (!view) return false;
  return view.kind === "worker"
    ? view.checks.length + view.unverified.length + view.decisions.length > 0
    : view.blocking.length + view.nits.length + view.risksChecked.length + view.dropped.length > 0;
}

/** `path:line`, or the path alone when the finding names no line. */
export function findingLocation(f: Pick<FindingView, "path" | "line">): string {
  if (!f.path) return "";
  return f.line == null ? f.path : `${f.path}:${f.line}`;
}
