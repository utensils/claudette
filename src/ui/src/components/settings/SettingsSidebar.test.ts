import { describe, expect, it } from "vitest";

import { getAppSections, navSectionIds } from "./SettingsSidebar";

describe("getAppSections", () => {
  it("always shows the Plugins (Claudette) section", () => {
    // Claudette's own plugin list is always visible — it's just
    // diagnostic info plus toggles, no marketplace dependency.
    expect(getAppSections().map((section) => section.id)).toContain(
      "plugins",
    );
  });

  it("omits Claude Code plugin management", () => {
    expect(getAppSections().map((section) => section.id)).not.toContain(
      "claude-code-plugins",
    );
  });

  it("shows the Community section", () => {
    expect(getAppSections().map((section) => section.id)).toContain(
      "community",
    );
  });

  it("keeps Usage out of the always-visible app sections", () => {
    expect(
      getAppSections().map((section) => section.id),
    ).not.toContain("usage");
  });

  it("always shows the Help section", () => {
    // Help is always-on (no experimental gate) — it surfaces the
    // shortcuts viewer + changelog link for any user.
    expect(getAppSections().map((s) => s.id)).toContain("help");
  });

  it("keeps Experimental reachable (it moved from More into Agents)", () => {
    expect(getAppSections().map((s) => s.id)).toContain("experimental");
  });

  it("does not show a standalone Workspace Apps section", () => {
    expect(
      getAppSections().map((section) => section.id),
    ).not.toContain("workspace-apps");
  });
});

describe("nav grouping", () => {
  it("lists every section once, group by group", () => {
    const ids = getAppSections().map((s) => s.id);
    expect(new Set(ids).size).toBe(ids.length);
    expect(ids).toEqual([
      ...navSectionIds("agents"),
      ...navSectionIds("workspaces"),
      ...navSectionIds("interface"),
      ...navSectionIds("system"),
    ]);
  });

  it("places Automation in Agents and Editor with the other Interface sections", () => {
    // The Editor section is where the git-gutter base preference lives. It
    // sits with Appearance, Keyboard and Notifications now that Settings is
    // grouped, rather than between Notifications and Git as in the flat list.
    expect(navSectionIds("agents")).toContain("automation");
    expect(navSectionIds("interface")).toEqual([
      "appearance",
      "editor",
      "keyboard",
      "notifications",
    ]);
    expect(navSectionIds("workspaces")).toContain("git");
  });

  it("splits the old Models page into providers and new chat defaults", () => {
    expect(navSectionIds("agents").slice(0, 3)).toEqual([
      "models",
      "new-chat-defaults",
      "pinned-prompts",
    ]);
  });
});
