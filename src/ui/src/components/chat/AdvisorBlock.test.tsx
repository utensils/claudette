// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";

import { ToolActivityRow } from "./ToolActivityRow";
import type { ToolActivity } from "../../stores/useAppStore";
import { serializeAdvisorResult } from "../../hooks/advisorStream";
import type { AdvisorResultContent } from "../../types/agent-events";
import "../../i18n";

const mountedRoots: Root[] = [];
const mountedContainers: HTMLElement[] = [];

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

afterEach(async () => {
  for (const root of mountedRoots.splice(0).reverse()) {
    await act(async () => {
      root.unmount();
    });
  }
  for (const container of mountedContainers.splice(0)) {
    container.remove();
  }
});

function advisor(content?: AdvisorResultContent): ToolActivity {
  return {
    toolUseId: "srvtoolu_01",
    toolName: "advisor",
    inputJson: "",
    resultText: content ? serializeAdvisorResult(content) : "",
    collapsed: true,
    summary: "",
  };
}

describe("advisor transcript entry", () => {
  it("shows a running consultation", async () => {
    const container = await render(
      <ToolActivityRow activity={advisor()} searchQuery="" live />,
    );
    expect(container.querySelector("[data-advisor-block]")).toBeTruthy();
    expect(container.textContent).toContain("Consulting advisor");
    expect(container.querySelector('[role="img"]')).toBeTruthy();
  });

  it("shows a consultation cut off by a stopped turn without a running glyph", async () => {
    const container = await render(
      <ToolActivityRow activity={advisor()} searchQuery="" />,
    );
    expect(container.textContent).toContain("Advisor consultation stopped");
    expect(container.textContent).not.toContain("Consulting advisor");
    expect(container.querySelector('[role="img"]')).toBeNull();
  });

  it("shows encrypted advice as a non-expandable consulted marker", async () => {
    const container = await render(
      <ToolActivityRow
        activity={advisor({ type: "advisor_redacted_result" })}
        searchQuery=""
      />,
    );
    expect(container.textContent).toContain("Advisor consulted");
    expect(container.querySelector("button")).toBeNull();
    expect(container.querySelector('[role="img"]')).toBeNull();
  });

  it("expands plaintext advice on click", async () => {
    const container = await render(
      <ToolActivityRow
        activity={advisor({ type: "advisor_result", text: "Check the parser first." })}
        searchQuery=""
      />,
    );
    const button = container.querySelector("button");
    expect(button?.getAttribute("aria-expanded")).toBe("false");
    expect(container.textContent).not.toContain("Check the parser first.");

    await act(async () => {
      button?.click();
    });
    expect(button?.getAttribute("aria-expanded")).toBe("true");
    expect(container.textContent).toContain("Check the parser first.");
  });

  it("names the error of a failed consultation", async () => {
    const container = await render(
      <ToolActivityRow
        activity={advisor({
          type: "advisor_tool_result_error",
          error_code: "max_uses_exceeded",
        })}
        searchQuery=""
      />,
    );
    expect(container.textContent).toContain("Advisor unavailable");
    expect(container.textContent).toContain("max_uses_exceeded");
  });
});
