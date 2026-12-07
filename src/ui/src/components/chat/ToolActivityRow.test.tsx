// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ToolActivity } from "../../stores/useAppStore";
import { useAppStore } from "../../stores/useAppStore";
import styles from "./ChatPanel.module.css";
import { ToolActivityRow } from "./ToolActivityRow";

const { highlightCalls, highlightCache } = vi.hoisted(() => ({
  highlightCalls: [] as Array<{ code: string; lang: string }>,
  highlightCache: new Map<string, string>(),
}));

vi.mock("../../utils/highlight", () => ({
  getCachedHighlight: (code: string, lang: string) =>
    highlightCache.get(`${lang}\0${code}`) ?? null,
  highlightCode: async (code: string, lang: string) => {
    highlightCalls.push({ code, lang });
    const html = `<span data-highlight-lang="${lang}">${code}</span>`;
    highlightCache.set(`${lang}\0${code}`, html);
    return html;
  },
}));

const mountedRoots: Root[] = [];
const mountedContainers: HTMLElement[] = [];

function activity(
  toolName: string,
  overrides: Partial<ToolActivity> = {},
): ToolActivity {
  return {
    toolUseId: `${toolName}-1`,
    toolName,
    inputJson: "{}",
    resultText: "done",
    collapsed: true,
    summary: "",
    ...overrides,
  };
}

async function render(node: React.ReactNode): Promise<HTMLElement> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  mountedRoots.push(root);
  mountedContainers.push(container);
  await act(async () => {
    root.render(node);
  });
  return container;
}

beforeEach(() => {
  highlightCalls.length = 0;
  highlightCache.clear();
  useAppStore.setState({
    expandedToolUseIds: {},
    extendedToolCallOutput: true,
    selectedWorkspaceId: "workspace-1",
    diffFiles: [],
    diffStagedFiles: null,
    diffSelectedFile: null,
    diffSelectedLayer: null,
    diffTabsByWorkspace: {},
    fileTabsByWorkspace: {},
    activeFileTabByWorkspace: {},
  });
});

afterEach(async () => {
  useAppStore.setState({
    expandedToolUseIds: {},
    extendedToolCallOutput: false,
  });
  for (const root of mountedRoots.splice(0).reverse()) {
    await act(async () => {
      root.unmount();
    });
  }
  for (const container of mountedContainers.splice(0)) {
    container.remove();
  }
});

describe("ToolActivityRow", () => {
  it("uses the compact row without a detail chevron when extended output is disabled", async () => {
    useAppStore.setState({ extendedToolCallOutput: false });
    const container = await render(
      <ToolActivityRow
        activity={activity("Bash", {
          inputJson: JSON.stringify({ command: "echo one" }),
        })}
        searchQuery=""
      />,
    );

    expect(container.textContent).toContain("Bash");
    expect(container.textContent).toContain("echo one");
    expect(container.querySelector("button[aria-expanded]")).toBeNull();
    expect(container.querySelector("pre")).toBeNull();
    expect(highlightCalls).toEqual([]);
  });

  it("toggles highlighted full input details for code-like tools", async () => {
    const sql = "WITH users AS (\n  SELECT * FROM users\n)\nSELECT * FROM users";
    const container = await render(
      <ToolActivityRow
        activity={activity("mcp__postgres__query", {
          inputJson: JSON.stringify({ sql }),
        })}
        searchQuery=""
      />,
    );

    const toggle = container.querySelector(
      'button[aria-label="Expand mcp__postgres__query input details"]',
    ) as HTMLButtonElement;
    expect(toggle).toBeTruthy();
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(container.querySelector("pre")).toBeNull();

    await act(async () => {
      toggle.click();
      await Promise.resolve();
    });

    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(highlightCalls).toEqual([{ code: sql, lang: "sql" }]);
    expect(container.querySelector("pre")?.textContent).toContain("WITH users");
    expect(container.innerHTML).toContain('data-highlight-lang="sql"');
    expect(container.querySelector("pre button")).toBeTruthy();

    await act(async () => {
      toggle.click();
    });
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(container.querySelector("pre")).toBeNull();
  });

  it("strips the MCP prefix from the visible name but keeps it in the toggle aria-label", async () => {
    // Inside an MCP container the server lives in the group header, so the
    // visible row shows the bare tool name. The toggle's accessible label
    // keeps the server-qualified name so it stays unambiguous for assistive
    // tech (two servers can each expose a `query` tool).
    const container = await render(
      <ToolActivityRow
        activity={activity("mcp__datadog__search_datadog_dashboards")}
        searchQuery=""
        mcp
      />,
    );

    const name = container.querySelector(
      `span.${styles.toolName}`,
    ) as HTMLElement;
    expect(name.textContent).toBe("search_datadog_dashboards");

    const toggle = container.querySelector(
      "button[aria-label]",
    ) as HTMLButtonElement;
    expect(toggle.getAttribute("aria-label")).toBe(
      "Expand mcp__datadog__search_datadog_dashboards input details",
    );
  });

  it("renders AskUserQuestion details as readable question text instead of raw JSON", async () => {
    const input = {
      questions: [
        {
          header: "Next step",
          question: "How should I proceed?",
          options: [
            { label: "Implement the fix", description: "Patch and test it." },
            { label: "Stop here" },
          ],
        },
      ],
    };
    const container = await render(
      <ToolActivityRow
        activity={activity("AskUserQuestion", {
          inputJson: JSON.stringify(input),
        })}
        searchQuery=""
      />,
    );

    const toggle = container.querySelector(
      'button[aria-label="Expand AskUserQuestion input details"]',
    ) as HTMLButtonElement;
    expect(toggle).toBeTruthy();

    await act(async () => {
      toggle.click();
      await Promise.resolve();
    });

    const details = container.querySelector("pre")?.textContent ?? "";
    expect(details).toContain('question: "How should I proceed?"');
    expect(details).toContain('label: "Implement the fix"');
    expect(details).not.toContain('{"questions"');
  });

  it("persists expanded state across row re-renders", async () => {
    const row = (
      <ToolActivityRow
        activity={activity("Bash", {
          toolUseId: "stable-tool-id",
          inputJson: JSON.stringify({ command: "echo one" }),
        })}
        searchQuery=""
      />
    );
    const container = await render(row);
    const toggle = container.querySelector("button") as HTMLButtonElement;

    await act(async () => {
      toggle.click();
      await Promise.resolve();
    });
    expect(toggle.getAttribute("aria-expanded")).toBe("true");

    await act(async () => {
      mountedRoots[0].render(row);
    });

    const toggleAfterRender = container.querySelector("button") as HTMLButtonElement;
    expect(toggleAfterRender.getAttribute("aria-expanded")).toBe("true");
    expect(container.querySelector("pre")?.textContent).toContain("echo one");
  });

  it("renders single-field non-code inputs as plain monospace details", async () => {
    const filePath = "/repo/src/ui.tsx";
    const container = await render(
      <ToolActivityRow
        activity={activity("Read", {
          inputJson: JSON.stringify({ file_path: filePath }),
        })}
        searchQuery=""
      />,
    );

    await act(async () => {
      (container.querySelector("button") as HTMLButtonElement).click();
    });

    expect(highlightCalls).toEqual([]);
    expect(container.querySelector("pre")?.textContent).toBe(filePath);
    expect(container.querySelector("code")?.className).toBe("");
  });

  it("renders structured non-code inputs as highlighted pretty JSON", async () => {
    const input = { pattern: "*.tsx", path: "/repo/src" };
    const pretty = JSON.stringify(input, null, 2);
    const container = await render(
      <ToolActivityRow
        activity={activity("Glob", {
          inputJson: JSON.stringify(input),
        })}
        searchQuery=""
      />,
    );

    await act(async () => {
      (container.querySelector("button") as HTMLButtonElement).click();
      await Promise.resolve();
    });

    expect(highlightCalls).toEqual([{ code: pretty, lang: "json" }]);
    expect(container.querySelector("pre")?.textContent).toContain('"pattern"');
    expect(container.innerHTML).toContain('data-highlight-lang="json"');
  });

  it("leads a tool row with its muted glyph and an untinted name", async () => {
    const container = await render(
      <ToolActivityRow activity={activity("Bash", { summary: "make test" })} searchQuery="" />,
    );
    const name = container.querySelector(`.${styles.toolName}`);
    expect(name?.getAttribute("style")).toBeNull();
    expect(name?.previousElementSibling?.classList.contains(styles.toolGlyph)).toBe(true);
  });

  it("drops the glyph inside an MCP group, whose header already shows the connector", async () => {
    const container = await render(
      <ToolActivityRow activity={activity("mcp__linear__get_issue")} searchQuery="" mcp />,
    );
    expect(container.querySelector(`.${styles.toolGlyph}`)).toBeNull();
  });

  it("renders Skill invocations as a 'Loaded skill <skill>' marker without a chevron", async () => {
    const container = await render(
      <ToolActivityRow
        activity={activity("Skill", {
          inputJson: JSON.stringify({ skill: "commit-changes", args: "wip" }),
          summary: "commit-changes wip",
        })}
        searchQuery=""
      />,
    );

    expect(container.textContent).toContain("commit-changes");
    expect(container.textContent).toContain("Loaded skill");
    // No expand affordance and no raw "Skill" tool-name label.
    expect(container.querySelector("button[aria-expanded]")).toBeNull();
    expect(container.querySelector("pre")).toBeNull();
  });

  it("falls back to the summary's first token when Skill input lacks a skill field", async () => {
    const container = await render(
      <ToolActivityRow
        activity={activity("Skill", {
          inputJson: "{}",
          summary: "rebase-on-main",
        })}
        searchQuery=""
      />,
    );

    expect(container.querySelector(`.${styles.skillActivationName}`)?.textContent).toBe(
      "rebase-on-main",
    );
  });

  it("renders edit details with real multiline strings instead of JSON escapes", async () => {
    const input = {
      file_path: "/repo/src/types.rs",
      old_string: "impl Cost {\n    fn label(&self) -> &str {\n        \"Sonnet\"\n    }\n}",
      new_string:
        "impl Cost {\n    fn label(&self) -> &str {\n        self.tier_label\n    }\n}",
    };
    const container = await render(
      <ToolActivityRow
        activity={activity("Edit", {
          inputJson: JSON.stringify(input),
        })}
        searchQuery=""
      />,
    );

    await act(async () => {
      (container.querySelector("button") as HTMLButtonElement).click();
      await Promise.resolve();
    });

    const text = container.querySelector("pre")?.textContent ?? "";
    expect(highlightCalls).toEqual([
      {
        code:
          'file_path: "/repo/src/types.rs"\n' +
          "old_string: |-\n" +
          "  impl Cost {\n" +
          "      fn label(&self) -> &str {\n" +
          '          "Sonnet"\n' +
          "      }\n" +
          "  }\n" +
          "new_string: |-\n" +
          "  impl Cost {\n" +
          "      fn label(&self) -> &str {\n" +
          "          self.tier_label\n" +
          "      }\n" +
          "  }",
        lang: "yaml",
      },
    ]);
    expect(text).toContain("old_string: |-");
    expect(text).toContain("new_string: |-");
    expect(text).toContain("self.tier_label");
    expect(text).not.toContain("\\n");
  });

  it("renders Codex fileChange details with the shared diff presentation", async () => {
    const container = await render(
      <ToolActivityRow
        activity={activity("Edit", {
          inputJson: JSON.stringify({
            changes: [
              {
                path: "src/app.ts",
                kind: "update",
                diff: ["@@ -1 +1 @@", "-old", "+new"].join("\n"),
              },
            ],
          }),
        })}
        searchQuery=""
      />,
    );

    expect(container.textContent).toContain("Editing");
    expect(container.textContent).toContain("src/app.ts");

    await act(async () => {
      (container.querySelector("button") as HTMLButtonElement).click();
      await Promise.resolve();
    });

    expect(highlightCalls).toEqual([
      {
        code: [
          "diff --git a/src/app.ts b/src/app.ts",
          "--- a/src/app.ts",
          "+++ b/src/app.ts",
          "@@ -1 +1 @@",
          "-old",
          "+new",
        ].join("\n"),
        lang: "diff",
      },
    ]);
    expect(container.querySelector("pre")?.textContent).toContain(
      "diff --git a/src/app.ts b/src/app.ts",
    );
  });

  it("opens an inline edit summary in the diff viewer when a diff is available", async () => {
    useAppStore.setState({
      diffFiles: [
        { path: "README.md", status: "Modified", additions: 2, deletions: 0 },
      ],
    });
    const container = await render(
      <ToolActivityRow
        activity={activity("Edit", {
          inputJson: JSON.stringify({
            file_path: "/repo/README.md",
            old_string: "old",
            new_string: "new\nagain",
          }),
        })}
        searchQuery=""
        worktreePath="/repo"
      />,
    );

    const fileButton = Array.from(container.querySelectorAll("button")).find(
      (button) => button.textContent?.includes("README.md"),
    );
    expect(fileButton).toBeTruthy();

    await act(async () => {
      fileButton?.click();
    });

    const state = useAppStore.getState();
    expect(state.diffSelectedFile).toBe("README.md");
    expect(state.diffTabsByWorkspace["workspace-1"]).toEqual([
      { path: "README.md", layer: null },
    ]);
    expect(state.fileTabsByWorkspace["workspace-1"]).toBeUndefined();
  });
});
