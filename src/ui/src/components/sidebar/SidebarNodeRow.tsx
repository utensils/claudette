import { FactoryGroup, type SidebarRowRenderer } from "./FactoryGroup";
import type { SidebarNode } from "./sidebarTree";

interface SidebarNodeRowProps {
  node: SidebarNode;
  renderRow: SidebarRowRenderer;
  dragEnabled: boolean;
  /** Hold-Cmd jump number for a visible row (not grouped by project). */
  jumpNumberFor?: (workspaceId: string) => number | undefined;
}

/** One sidebar entry: a workspace row, or a factory group. */
export function SidebarNodeRow({
  node,
  renderRow,
  dragEnabled,
  jumpNumberFor,
}: SidebarNodeRowProps) {
  if (node.kind === "factory") {
    return (
      <FactoryGroup
        node={node}
        renderRow={renderRow}
        dragEnabled={dragEnabled}
        jumpNumberFor={jumpNumberFor}
      />
    );
  }
  return renderRow(node.workspace, {
    dragEnabled,
    jumpNumber: jumpNumberFor?.(node.workspace.id),
  });
}

/** Key for a node in a list: its workspace, or its factory's lead. */
export function sidebarNodeKey(node: SidebarNode): string {
  return node.kind === "factory" ? node.lead.id : node.workspace.id;
}
