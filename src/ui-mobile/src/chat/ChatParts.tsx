import type { ReactElement } from "react";
import { useTranslation } from "react-i18next";
import { Card, Icon, ModelChip, StatusGlyph, type IconName } from "../design";
import type { Subagent, TimelineItem } from "./timeline";
import styles from "./ChatParts.module.css";

const TOOL_ICON: Record<string, IconName> = {
  Grep: "search",
  Glob: "search",
  Read: "file",
  Edit: "file-code",
  MultiEdit: "file-code",
  Write: "file-code",
  Bash: "terminal",
};

/** One tool call, collapsed to a single line: its name and what it touched. */
export function ToolRow({ name, target }: { name: string; target: string | null }) {
  return (
    <li className={styles.tool}>
      <Icon name={TOOL_ICON[name] ?? "file-text"} size={13} />
      <span className={styles.toolText}>
        <b className={styles.toolName}>{name}</b>
        {target ? <span className={styles.toolTarget}> {target}</span> : null}
      </span>
    </li>
  );
}

/** All of a turn's subagents in one card: how many, how many run, their model and the live line. */
export function SubagentCard({ agents }: { agents: Subagent[] }) {
  const { t } = useTranslation("chat");
  const running = agents.filter((a) => a.running);
  const model = agents.find((a) => a.model)?.model ?? null;
  const live = running.find((a) => a.lastTool) ?? null;
  // Running while any agent runs; else stopped if one ended badly; else done.
  const glyph = running.length > 0 ? "running" : agents.some((a) => a.failed) ? "stopped" : "done";
  return (
    <Card as="section" className={styles.agents}>
      <div className={styles.agentsHead}>
        <StatusGlyph state={glyph} size="sm" />
        <b className={styles.agentsCount}>{t("agents_count", { count: agents.length })}</b>
        <span className={styles.agentsRunning}>{t("agents_running", { count: running.length })}</span>
        {model ? <ModelChip model={model} className={styles.agentsModel} /> : null}
      </div>
      {live ? (
        <p className={styles.agentsLive}>
          {[live.description, live.lastTool, live.lastTarget].filter(Boolean).join(" · ")}
        </p>
      ) : null}
    </Card>
  );
}

export function TimelineList({ items }: { items: readonly TimelineItem[] }) {
  // Consecutive tool calls share one list so VoiceOver reads them as a group.
  const out: ReactElement[] = [];
  let tools: Extract<TimelineItem, { kind: "tool" }>[] = [];
  const flush = () => {
    if (tools.length === 0) return;
    out.push(
      <ul key={`tools-${tools[0].id}`} className={styles.tools}>
        {tools.map((t) => (
          <ToolRow key={t.id} name={t.name} target={t.target} />
        ))}
      </ul>,
    );
    tools = [];
  };
  for (const item of items) {
    if (item.kind === "tool") {
      tools.push(item);
      continue;
    }
    flush();
    if (item.kind === "agents") out.push(<SubagentCard key={item.id} agents={item.agents} />);
    else
      out.push(
        <p key={item.id} className={item.role === "user" ? styles.user : item.role === "system" ? styles.system : styles.assistant}>
          {item.text}
        </p>,
      );
  }
  flush();
  return <>{out}</>;
}
