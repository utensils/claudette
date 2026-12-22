import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const CSS_DIR = join(__dirname);

function readCss(file: string): string {
  return readFileSync(join(CSS_DIR, file), "utf8");
}

function ruleBody(css: string, selector: string): string {
  const re = new RegExp(
    `${selector.replace(/[.*+?^${}()|[\\]\\\\]/g, "\\$&")}\\s*{([^}]*)}`,
  );
  const match = css.match(re);
  if (!match) throw new Error(`selector ${selector} not found in CSS`);
  return match[1];
}

describe("Sidebar.module.css invariants", () => {
  it("keeps project hover actions inside narrow sidebar rows", () => {
    const css = readCss("Sidebar.module.css");
    const repoName = ruleBody(css, ".repoName");
    const repoTitle = ruleBody(css, ".repoTitle");
    const iconBtn = ruleBody(css, ".iconBtn");

    expect(repoName).toMatch(/min-width:\s*0\s*;/);
    expect(repoTitle).toMatch(/overflow:\s*hidden\s*;/);
    expect(repoTitle).toMatch(/text-overflow:\s*ellipsis\s*;/);
    expect(repoTitle).toMatch(/white-space:\s*nowrap\s*;/);
    expect(iconBtn).toMatch(/flex-shrink:\s*0\s*;/);
  });

  it("reveals project action buttons on hover and keyboard focus", () => {
    const css = readCss("Sidebar.module.css");

    expect(css).toMatch(/\.repoHeader:hover\s+\.iconBtn,/);
    expect(css).toMatch(/\.repoHeader:focus-within\s+\.iconBtn,/);
    expect(css).toMatch(/\.wsItem:hover\s+\.iconBtn\s*{\s*opacity:\s*1\s*;/);
  });
});

describe("factory header row", () => {
  it("keeps the factory name from collapsing and lets the count pill shrink first", () => {
    const css = readCss("Sidebar.module.css");
    expect(css).toMatch(/\.factoryHeader\s+\.wsInfo\s*{[^}]*min-width:\s*8ch\s*;/);
    const count = ruleBody(css, ".factoryPillCount");
    expect(count).toMatch(/flex-shrink:\s*1000\s*;/);
    expect(count).toMatch(/min-width:\s*0\s*;/);
    expect(ruleBody(css, ".factoryPill")).toMatch(/flex-shrink:\s*0\s*;/);
  });
});

describe("workspace row refresh rules", () => {
  it("keeps rows at least 44px tall and ellipsizes the name and branch", () => {
    const css = readCss("Sidebar.module.css");
    expect(ruleBody(css, ".wsItem")).toMatch(/min-height:\s*44px\s*;/);
    for (const selector of [".wsName", ".wsBranch"]) {
      const body = ruleBody(css, selector);
      expect(body).toMatch(/white-space:\s*nowrap\s*;/);
      expect(body).toMatch(/text-overflow:\s*ellipsis\s*;/);
    }
  });

  it("sets the name in body-strong and the branch in dim mono meta", () => {
    const css = readCss("Sidebar.module.css");
    const name = ruleBody(css, ".wsName");
    expect(name).toMatch(/font-size:\s*var\(--type-body-strong-size\)/);
    expect(name).toMatch(/font-weight:\s*var\(--type-body-strong-weight\)/);
    const branch = ruleBody(css, ".wsBranch");
    expect(branch).toMatch(/font-size:\s*var\(--type-meta-size\)/);
    expect(branch).toMatch(/font-family:\s*var\(--font-mono\)/);
    expect(branch).toMatch(/color:\s*var\(--text-dim\)/);
  });

  it("selects with the selected-bg wash and no coral bar", () => {
    const css = readCss("Sidebar.module.css");
    expect(ruleBody(css, ".wsSelected,\n.wsSelected:hover")).toMatch(
      /background:\s*var\(--selected-bg\)/,
    );
    expect(css).not.toMatch(/\.wsSelected::before/);
  });

  it("uses sentence-case captions instead of tracked uppercase labels", () => {
    for (const file of ["Sidebar.module.css", "HelpMenu.module.css", "WorkspaceRow.module.css"]) {
      expect(readCss(file)).not.toMatch(/text-transform:\s*uppercase/);
    }
    expect(ruleBody(readCss("Sidebar.module.css"), ".title")).toMatch(
      /font-size:\s*var\(--type-caption-size\)/,
    );
  });

  it("keeps counts dim and mono, never coral", () => {
    const sidebar = readCss("Sidebar.module.css");
    for (const selector of [".runningBadge", ".statusGroupCount"]) {
      const body = ruleBody(sidebar, selector);
      expect(body).toMatch(/font-family:\s*var\(--font-mono\)/);
      expect(body).toMatch(/color:\s*var\(--text-dim\)/);
      expect(body).not.toMatch(/accent-primary/);
    }
    const row = readCss("WorkspaceRow.module.css");
    expect(ruleBody(row, ".attentionCount")).toMatch(/color:\s*var\(--text-dim\)/);
    expect(ruleBody(row, ".attentionAsk")).toMatch(/color:\s*var\(--badge-ask\)/);
    expect(ruleBody(row, ".elapsed")).toMatch(/font-family:\s*var\(--font-mono\)/);
    expect(ruleBody(row, ".elapsed")).toMatch(/font-size:\s*var\(--type-micro-size\)/);
  });

  it("only uses coral for running state in the sidebar modules", () => {
    expect(readCss("Sidebar.module.css")).not.toMatch(/--accent-primary\b/);
    expect(readCss("WorkspaceRow.module.css")).not.toMatch(/--accent-primary\b/);
    expect(readCss("PrTag.module.css")).not.toMatch(/--accent-primary\b/);
  });

  it("references the global keyframes instead of local copies", () => {
    for (const file of [
      "Sidebar.module.css",
      "HelpMenu.module.css",
      "SidebarNavRow.module.css",
      "WorkspaceRow.module.css",
    ]) {
      expect(readCss(file)).not.toMatch(/@keyframes/);
    }
  });

  it("draws no spinners: agent state is AgentStatus, other waits are static", () => {
    for (const file of [
      "Sidebar.module.css",
      "HelpMenu.module.css",
      "SidebarNavRow.module.css",
      "WorkspaceRow.module.css",
    ]) {
      const css = readCss(file);
      expect(css).not.toMatch(/global\(spin\)/);
      expect(css).not.toMatch(/conic-gradient/);
    }
    expect(ruleBody(readCss("Sidebar.module.css"), ".runningIcon")).toMatch(
      /color:\s*var\(--text-muted\)/,
    );
    expect(ruleBody(readCss("WorkspaceRow.module.css"), ".pendingGlyph")).toMatch(
      /color:\s*var\(--text-muted\)/,
    );
  });

  it("keeps the PR tag neutral and mono, red only when failing", () => {
    const css = readCss("PrTag.module.css");
    expect(ruleBody(css, ".tag")).toMatch(/color:\s*var\(--text-muted\)/);
    expect(ruleBody(css, ".failing")).toMatch(/color:\s*var\(--status-stopped\)/);
    const number = ruleBody(css, ".number");
    expect(number).toMatch(/font-family:\s*var\(--font-mono\)/);
    expect(number).toMatch(/font-variant-numeric:\s*tabular-nums/);
    expect(number).toMatch(/font-size:\s*var\(--type-meta-size\)/);
  });
});

describe("sidebar nav rows", () => {
  it("selects with the same wash as a workspace row", () => {
    const css = readCss("SidebarNavRow.module.css");
    expect(ruleBody(css, ".current,\n.current:hover")).toMatch(/background:\s*var\(--selected-bg\)/);
  });

  it("keeps labels whole and drops the status whole when it doesn't fit", () => {
    const css = readCss("SidebarNavRow.module.css");
    const row = ruleBody(css, ".row");
    expect(row).toMatch(/flex-wrap:\s*wrap\s*;/);
    expect(row).toMatch(/height:\s*32px\s*;/);
    expect(row).toMatch(/overflow:\s*hidden\s*;/);
    const label = ruleBody(css, ".label");
    expect(label).toMatch(/flex:\s*0 0 auto\s*;/);
    expect(label).toMatch(/white-space:\s*nowrap\s*;/);
    expect(label).toMatch(/text-overflow:\s*ellipsis\s*;/);
    expect(ruleBody(css, ".status")).toMatch(/flex:\s*0 0 auto\s*;/);
  });

  it("keeps counts dim and mono, and coral only for a running schedule", () => {
    const css = readCss("SidebarNavRow.module.css");
    const count = ruleBody(css, ".count");
    expect(count).toMatch(/font-family:\s*var\(--font-mono\)/);
    expect(count).toMatch(/color:\s*var\(--text-dim\)/);
    expect(ruleBody(css, ".needsYou")).toMatch(/color:\s*var\(--badge-ask\)/);
    expect(ruleBody(css, ".running")).toMatch(/color:\s*var\(--accent-text\)/);
    expect(css).not.toMatch(/--accent-primary\b/);
  });
});
