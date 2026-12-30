// @vitest-environment happy-dom

import { readFileSync } from "node:fs";
import { join } from "node:path";
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { AgentApproval } from "../../stores/useAppStore";
import { AgentApprovalCard } from "./AgentApprovalCard";
import styles from "./PlanApprovalCard.module.css";

// Interpolating mock — mirrors i18next's `{{var}}` substitution so the
// tests can verify the agent name actually lands in the rendered title /
// description (the card renders raw keys when no values pass through).
vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, values?: Record<string, string>) => {
      if (!values) return key;
      return Object.entries(values).reduce(
        (acc, [name, value]) => acc.replace(`{{${name}}}`, value),
        key.includes("{{") ? key : `${key}[${Object.values(values).join(",")}]`,
      );
    },
  }),
}));

const mountedRoots: Root[] = [];
const mountedContainers: HTMLElement[] = [];

async function render(node: ReactNode): Promise<HTMLElement> {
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

function makeApproval(overrides: Partial<AgentApproval> = {}): AgentApproval {
  return {
    sessionId: "session-1",
    toolUseId: "approval-1",
    kind: "commandExecution",
    details: [{ labelKey: "command", value: "cargo test" }],
    ...overrides,
  };
}

function buttonNamed(container: HTMLElement, label: string): HTMLButtonElement {
  const button = Array.from(container.querySelectorAll("button")).find((node) =>
    node.textContent?.includes(label),
  );
  if (!(button instanceof HTMLButtonElement)) {
    throw new Error(`button ${label} not found`);
  }
  return button;
}

async function click(button: HTMLButtonElement): Promise<void> {
  await act(async () => {
    button.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
}

async function inputText(textarea: HTMLTextAreaElement, value: string): Promise<void> {
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(
      HTMLTextAreaElement.prototype,
      "value",
    )?.set;
    setter?.call(textarea, value);
    textarea.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

afterEach(async () => {
  for (const root of mountedRoots.splice(0).reverse()) {
    await act(async () => {
      root.unmount();
    });
  }
  for (const container of mountedContainers.splice(0)) {
    container.remove();
  }
  vi.restoreAllMocks();
});

describe("AgentApprovalCard", () => {
  it("shows a value with its line breaks, as it will be sent", async () => {
    const value = "gh pr comment https://h.test/pull/7 --body 'one\n\n  two'";
    const container = await render(
      <AgentApprovalCard
        approval={makeApproval({ details: [{ labelKey: "command", value }] })}
        onRespond={vi.fn()}
      />,
    );
    expect(container.querySelector(`.${styles.permValue}`)?.textContent).toBe(value);
    const css = readFileSync(join(__dirname, "PlanApprovalCard.module.css"), "utf8");
    expect(css).toMatch(/\n\.permValue \{[^}]*white-space: pre-wrap;/);
  });

  it("omits deny feedback when the approval cannot forward a reason", async () => {
    const onRespond = vi.fn();
    const container = await render(
      <AgentApprovalCard
        approval={makeApproval({ supportsDenyReason: false })}
        onRespond={onRespond}
      />,
    );

    expect(container.querySelector("textarea")).toBeNull();

    await click(buttonNamed(container, "agent_approval_deny"));
    expect(onRespond).toHaveBeenCalledWith(false, undefined);
  });

  it("keeps deny feedback for approvals that support a reason", async () => {
    const onRespond = vi.fn();
    const container = await render(
      <AgentApprovalCard approval={makeApproval()} onRespond={onRespond} />,
    );
    const textarea = container.querySelector("textarea");

    expect(textarea).toBeInstanceOf(HTMLTextAreaElement);
    await inputText(textarea as HTMLTextAreaElement, "not this command");
    await click(buttonNamed(container, "agent_approval_deny"));

    expect(onRespond).toHaveBeenCalledWith(false, "not this command");
  });

  it("interpolates approval.agentLabel into the title and description", async () => {
    // Regression: Pi-originated approvals carry `agentLabel = "Pi"`.
    // The shared approval card used to hardcode "Codex" in the
    // localized copy, which was confusing when a Pi-routed model
    // triggered the prompt.
    const container = await render(
      <AgentApprovalCard
        approval={makeApproval({ agentLabel: "Pi" })}
        onRespond={vi.fn()}
      />,
    );
    expect(container.textContent ?? "").toContain("Pi");
  });

  it("defaults to 'Codex' when approval.agentLabel is missing", async () => {
    // Codex's own approvals don't set `agentLabel`, so the card falls
    // back to the historical wording. Guard the existing UX from
    // accidental Codex → undefined drift.
    const container = await render(
      <AgentApprovalCard approval={makeApproval()} onRespond={vi.fn()} />,
    );
    expect(container.textContent ?? "").toContain("Codex");
  });

  it("renders securityWarning and forwards selected ACP optionId", async () => {
    const onRespond = vi.fn();
    const container = await render(
      <AgentApprovalCard
        approval={makeApproval({
          agentLabel: "Antigravity",
          securityWarning: "Command modifies git history",
          options: [
            { optionId: "allow_once", label: "Allow once", kind: "allow_once" },
            { optionId: "allow_always", label: "Always allow", kind: "allow_always" },
            { optionId: "reject_once", label: "Deny", kind: "reject_once" },
          ],
        })}
        onRespond={onRespond}
      />,
    );

    expect(container.textContent ?? "").toContain("Command modifies git history");
    await click(buttonNamed(container, "Always allow"));
    expect(onRespond).toHaveBeenCalledWith(true, undefined, "allow_always");
  });

  const ONCE = { optionId: "o", label: "Allow once", kind: "allow_once" };
  const ALWAYS = { optionId: "a", label: "Always allow git push", kind: "allow_always" };
  const REJECT = { optionId: "r", label: "No", kind: "reject_once" };
  const ODD = { optionId: "x", label: "Allow for this folder", kind: "allow_folder" };

  async function approveNames(options: (typeof ONCE)[]) {
    const onRespond = vi.fn();
    const container = await render(
      <AgentApprovalCard approval={makeApproval({ options, supportsDenyReason: false })} onRespond={onRespond} />,
    );
    const names = Array.from(container.querySelectorAll("button"), (b) => b.textContent);
    return { container, onRespond, names: names.filter((n) => n !== "agent_approval_deny") };
  }

  it("Approve sends the allow-once option when it is the only one that allows", async () => {
    const { container, onRespond, names } = await approveNames([REJECT, ONCE]);
    expect(names).toEqual(["agent_approval_approve"]);
    await click(buttonNamed(container, "agent_approval_approve"));
    expect(onRespond).toHaveBeenCalledWith(true, undefined, "o");
  });

  it("offers a lasting option under its own name, and no Approve, when nothing allows once", async () => {
    const { container, onRespond, names } = await approveNames([ALWAYS, ODD, REJECT]);
    expect(names).toEqual([
      "agent_approval_always: Always allow git push",
      "agent_approval_lasting: Allow for this folder",
    ]);
    expect(container.textContent).toContain("agent_approval_not_once");
    await click(buttonNamed(container, "agent_approval_always: Always allow git push"));
    expect(onRespond).toHaveBeenCalledWith(true, undefined, "a");
  });

  it("says that an option lasts, whatever the agent calls it and whatever else it offers", async () => {
    const { container, onRespond, names } = await approveNames([
      { ...ONCE, label: "Allow" },
      { ...ALWAYS, label: "Allow once" },
    ]);
    expect(names).toEqual(["Allow", "agent_approval_always: Allow once"]);
    await click(buttonNamed(container, "Allow"));
    expect(onRespond).toHaveBeenLastCalledWith(true, undefined, "o");
  });

  it("names an option itself when the agent's name shows nothing", async () => {
    const blank = [ONCE, ALWAYS].map((o) => ({ ...o, label: "\u200b" }));
    expect((await approveNames(blank)).names).toEqual(["agent_approval_approve", "agent_approval_always"]);
    expect((await approveNames([{ ...ODD, label: "" }])).names).toEqual(["agent_approval_lasting"]);
  });

  it.each([["only options that refuse", [REJECT]], ["no options at all", []]])(
    "offers only Deny for %s",
    async (_, options) => {
      const { container, names } = await approveNames(options);
      expect(names).toEqual([]);
      expect(container.textContent).toContain("agent_approval_none");
    },
  );
});
