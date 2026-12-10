// @vitest-environment happy-dom

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import type { DocumentRecord } from "../../../types/documents";
import { cleanupUi, renderUi } from "../../ui/test-render";
import { ToolActivityRow } from "../ToolActivityRow";
import { ToolActivitiesSection } from "../ToolActivitiesSection";
import { invalidateDocumentLookup, resetDocumentLookups } from "./useDocumentRecord";
import {
  DOC_ID,
  conflictBody,
  createInput,
  createdBody,
  docActivity,
  editInput,
  editedBody,
  wrapResult,
} from "./docToolShapes.test-util";
import "../../../i18n";
import { DRAFT_LIFECYCLE } from "../../documents/lifecycleFixture";

const mocks = vi.hoisted(() => ({
  getDocument: vi.fn(),
  stopAgent: vi.fn(() => Promise.resolve()),
  getDocumentsSettings: vi.fn(),
  setDocumentsCdnAllowlist: vi.fn(),
}));

// The shared thumbnail, recorded so the card's use of it can be checked.
const thumbnails = vi.hoisted(() => ({ props: [] as Record<string, unknown>[] }));
vi.mock("../../documents/DocumentThumbnail", () => ({
  DocumentThumbnail: (props: Record<string, unknown>) => {
    thumbnails.props.push(props);
    return <div data-testid="document-thumbnail" />;
  },
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(() => Promise.resolve()) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => {})) }));
vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});

const SESSION_A = "session-a";
const SESSION_B = "session-b";

function record(overrides: Partial<DocumentRecord> = {}): DocumentRecord {
  return {
    id: DOC_ID,
    title: "Checkout got slower in 2.4",
    description: "",
    tags: [],
    current_version: 2,
    pinned: false,
    archived: false,
    provenance: {
      harness: "claude_code",
      repository_id: null,
      repository_name: null,
      workspace_id: null,
      workspace_name: null,
      chat_session_id: null,
      chat_message_id: null,
    },
    created_at: "2026-12-09T00:00:00Z",
    updated_at: "2026-12-09T00:00:00Z",
    ...DRAFT_LIFECYCLE,
    ...overrides,
  };
}

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

function button(container: HTMLElement, text: string): HTMLButtonElement {
  const found = [...container.querySelectorAll("button")].find(
    (b) => b.textContent?.trim() === text,
  );
  if (!found) throw new Error(`no button "${text}" in: ${container.textContent}`);
  return found;
}

async function click(el: HTMLElement) {
  await act(async () => {
    el.click();
  });
  await flush();
}

beforeEach(() => {
  thumbnails.props.length = 0;
  resetDocumentLookups();
  mocks.getDocument.mockReset();
  mocks.getDocument.mockResolvedValue(record());
  mocks.stopAgent.mockClear();
  mocks.getDocumentsSettings.mockReset();
  mocks.setDocumentsCdnAllowlist.mockReset();
  useAppStore.setState({
    toolActivities: {},
    completedTurns: {},
    queuedMessages: {},
    queuedMessageAutoDispatchPaused: {},
    documentPane: null,
    documentsOpen: false,
    openDocument: null,
    selectedSessionIdByWorkspaceId: { "ws-1": SESSION_B },
  });
});

afterEach(async () => {
  await cleanupUi();
  document.body.innerHTML = "";
});

describe("writing card", () => {
  it("shows the title, the streamed size and a Stop that stops only its own session", async () => {
    const activity = docActivity(
      "claude_code",
      "doc_create",
      '{"title":"Nightly flake report","html":"<p>abc',
      "",
    );
    useAppStore.setState({
      toolActivities: { [SESSION_A]: [activity] },
      queuedMessages: {
        [SESSION_A]: [{ id: "q1", content: "next" }],
        [SESSION_B]: [{ id: "q2", content: "other" }],
      },
    });
    const { container } = await renderUi(
      <ToolActivitiesSection sessionId={SESSION_A} toolDisplayMode="grouped" searchQuery="" />,
    );
    const card = container.querySelector('[data-testid="document-card"]');
    expect(card?.getAttribute("data-state")).toBe("writing");
    expect(card?.textContent).toContain("Writing a document");
    expect(card?.textContent).toContain("Nightly flake report");
    expect(card?.textContent).toMatch(/\d+ B so far/);

    await click(button(container, "Stop"));
    expect(mocks.stopAgent).toHaveBeenCalledTimes(1);
    expect(mocks.stopAgent).toHaveBeenCalledWith(SESSION_A);
    const paused = useAppStore.getState().queuedMessageAutoDispatchPaused;
    expect(paused[SESSION_A]).toBe(true);
    expect(paused[SESSION_B]).toBeFalsy();
  });

  it("omits the counter when the harness delivers the input whole", async () => {
    const activity = docActivity("codex", "doc_create", createInput(), "");
    const { container } = await renderUi(
      <ToolActivityRow activity={activity} sessionId={SESSION_A} searchQuery="" live />,
    );
    expect(container.textContent).toContain("Writing a document");
    expect(container.textContent).not.toContain("so far");
  });

  it("renders the ordinary row, without Stop, once the turn has ended with no result", async () => {
    // Antigravity's empty result for a completed call, reopened.
    const activity = docActivity("antigravity", "doc_create", createInput(), "");
    const { container } = await renderUi(
      <ToolActivityRow activity={activity} sessionId={SESSION_A} searchQuery="" />,
    );
    expect(container.querySelector('[data-testid="document-card"]')).toBeNull();
    expect(container.textContent).toContain("mcp__claudette__doc_create");
    expect(container.textContent).not.toContain("Stop");
  });

  it("renders the ordinary row for Codex's status-only result, live or reopened", async () => {
    const activity = docActivity("codex", "doc_create", createInput(), JSON.stringify({ status: "completed" }));
    for (const live of [true, false]) {
      const { container } = await renderUi(
        <ToolActivityRow activity={activity} sessionId={SESSION_A} searchQuery="" live={live} />,
      );
      expect(container.querySelector('[data-testid="document-card"]')).toBeNull();
      expect(container.textContent).toContain("mcp__claudette__doc_create");
      await cleanupUi();
    }
  });
});

describe("published card", () => {
  it("shows the summary, never the document, and opens it beside the chat or in the library", async () => {
    const activity = docActivity("claude_code", "doc_create", createInput(), wrapResult("claude_code", [createdBody()]));
    const { container } = await renderUi(<ToolActivityRow activity={activity} searchQuery="" />);
    await flush();
    const card = container.querySelector('[data-testid="document-card"]');
    expect(card?.getAttribute("data-state")).toBe("published");
    expect(card?.textContent).toContain("Checkout got slower in 2.4");
    expect(card?.textContent).toContain("Address lookups explain the p95 jump.");
    expect(card?.textContent).toContain("v1");
    expect(card?.textContent).toContain("chart.js");
    // The thumbnail is the shared lazy, non-interactive DocumentThumbnail,
    // given the document and version and nothing else (no handlers).
    expect(card?.querySelector('[data-testid="document-thumbnail"]')).toBeTruthy();
    expect(thumbnails.props.at(-1)).toEqual({ documentId: DOC_ID, version: 1 });
    // Nothing else on the card embeds a document.
    expect(container.querySelector("iframe")).toBeNull();
    expect(container.innerHTML).not.toContain("<h1>Checkout</h1>");

    await click(button(container, "Open"));
    expect(useAppStore.getState().documentPane).toEqual({ documentId: DOC_ID, version: 1, compareTo: null });

    await click(button(container, "Versions"));
    expect(useAppStore.getState().documentsOpen).toBe(true);
    expect(useAppStore.getState().openDocument).toEqual({ documentId: DOC_ID, version: 1, compareTo: null });
  });

  it("renders agent text as text", async () => {
    const activity = docActivity(
      "claude_code",
      "doc_create",
      createInput({ description: '<img src=x onerror="alert(1)">' }),
      wrapResult("claude_code", [createdBody({ title: "<b>bold</b>" })]),
    );
    const { container } = await renderUi(<ToolActivityRow activity={activity} searchQuery="" />);
    await flush();
    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector("b")).toBeNull();
    expect(container.textContent).toContain("<b>bold</b>");
  });

  it("goes quiet when the document is gone, after one lookup per document", async () => {
    mocks.getDocument.mockRejectedValue(`No document with id ${DOC_ID}.`);
    const result = wrapResult("codex", [createdBody()]);
    const one = docActivity("codex", "doc_create", createInput(), result);
    const two = docActivity("codex", "doc_create", createInput(), result);
    const { container, rerender } = await renderUi(
      <>
        <ToolActivityRow activity={one} searchQuery="" />
        <ToolActivityRow activity={two} searchQuery="" />
      </>,
    );
    await flush();
    expect(container.querySelectorAll('[data-testid="document-card"]')).toHaveLength(2);
    expect(container.textContent).toContain("This document is no longer available.");
    expect(container.querySelector("button")).toBeNull();
    expect(container.textContent).not.toMatch(/error/i);
    await rerender(
      <>
        <ToolActivityRow activity={one} searchQuery="x" />
        <ToolActivityRow activity={two} searchQuery="x" />
      </>,
    );
    await flush();
    expect(mocks.getDocument).toHaveBeenCalledTimes(1);
  });

  it("looks again when the document changes", async () => {
    mocks.getDocument.mockRejectedValueOnce("database is locked");
    const activity = docActivity("codex", "doc_create", createInput(), wrapResult("codex", [createdBody()]));
    const { container } = await renderUi(<ToolActivityRow activity={activity} searchQuery="" />);
    await flush();
    expect(container.textContent).toContain("no longer available");
    await act(async () => invalidateDocumentLookup(DOC_ID));
    await flush();
    expect(mocks.getDocument).toHaveBeenCalledTimes(2);
    expect(container.textContent).toContain("Versions");
  });

  it("retries a lookup that failed for another reason on the next mount", async () => {
    mocks.getDocument.mockRejectedValueOnce("database is locked");
    const activity = docActivity("codex", "doc_create", createInput(), wrapResult("codex", [createdBody()]));
    await renderUi(<ToolActivityRow activity={activity} searchQuery="" />);
    await flush();
    await cleanupUi();
    const { container } = await renderUi(<ToolActivityRow activity={activity} searchQuery="" />);
    await flush();
    expect(mocks.getDocument).toHaveBeenCalledTimes(2);
    expect(container.textContent).not.toContain("no longer available");
    expect(container.textContent).toContain("Versions");
  });
});

describe("revision card", () => {
  it("shows the version step, churn and summary, and opens or compares", async () => {
    const activity = docActivity("antigravity", "doc_edit", editInput(1), wrapResult("antigravity", [editedBody()]));
    const { container } = await renderUi(<ToolActivityRow activity={activity} searchQuery="" />);
    await flush();
    const card = container.querySelector('[data-testid="document-card"]');
    expect(card?.getAttribute("data-state")).toBe("revision");
    expect(card?.textContent).toContain("v1 → v2");
    expect(card?.textContent).toContain("+6 −1");
    expect(card?.textContent).toContain("Add p99 to the latency toggle");

    await click(button(container, "Open v2"));
    expect(useAppStore.getState().documentPane).toEqual({ documentId: DOC_ID, version: 2, compareTo: null });

    await click(button(container, "Compare"));
    expect(useAppStore.getState().documentsOpen).toBe(true);
    expect(useAppStore.getState().openDocument).toEqual({ documentId: DOC_ID, version: 2, compareTo: 1 });
  });
});

describe("blocked host card", () => {
  const warned = (host: string) =>
    docActivity(
      "claude_code",
      "doc_create",
      createInput(),
      wrapResult("claude_code", [
        createdBody({
          warnings: [
            { code: "blocked_script_host", message: `${host} is not on the allowlist, so its script did not load.`, host },
          ],
        }),
      ]),
    );

  it("names the host, opens anyway, and allows the host after a confirm", async () => {
    mocks.getDocumentsSettings.mockResolvedValue({
      enabled: true,
      available: true,
      unavailable_reason: null,
      cdn_allowlist: ["cdn.jsdelivr.net"],
      default_cdn_allowlist: ["cdn.jsdelivr.net"],
      claude_artifacts_mode: "agent_chooses",
    });
    mocks.setDocumentsCdnAllowlist.mockImplementation((hosts: string[]) => Promise.resolve(hosts));
    const { container } = await renderUi(<ToolActivityRow activity={warned("cdn.plot.ly")} searchQuery="" />);
    await flush();
    expect(container.textContent).toContain("cdn.plot.ly is not on the allowlist");

    await click(button(container, "Open anyway"));
    expect(useAppStore.getState().documentPane?.documentId).toBe(DOC_ID);

    await click(button(container, "Allow host"));
    expect(mocks.setDocumentsCdnAllowlist).not.toHaveBeenCalled();
    const dialogHost = document.body.querySelector('[data-testid="document-allow-host-name"]');
    expect(dialogHost?.textContent).toBe("cdn.plot.ly");
    const confirm = [...document.body.querySelectorAll("button")].find(
      (b) => b.textContent === "Allow host" && b.closest('[role="dialog"]'),
    );
    expect(confirm).toBeTruthy();
    await click(confirm as HTMLButtonElement);
    expect(mocks.setDocumentsCdnAllowlist).toHaveBeenCalledWith(["cdn.jsdelivr.net", "cdn.plot.ly"]);
    expect(container.textContent).toContain("Host allowed.");
  });

  it("treats an already allowed host as allowed without writing", async () => {
    mocks.getDocumentsSettings.mockResolvedValue({ cdn_allowlist: ["cdn.jsdelivr.net", "cdn.plot.ly"] });
    const { container } = await renderUi(<ToolActivityRow activity={warned("cdn.plot.ly")} searchQuery="" />);
    await flush();
    await click(button(container, "Allow host"));
    const confirm = [...document.body.querySelectorAll('[role="dialog"] button')].find(
      (b) => b.textContent === "Allow host",
    ) as HTMLButtonElement;
    await click(confirm);
    expect(mocks.setDocumentsCdnAllowlist).not.toHaveBeenCalled();
    expect(container.textContent).toContain("Host allowed.");
  });

  it("shows the publish checks as a quiet count, not the blocked state (D28)", async () => {
    const codes = ["block_schema", "raw_colour", "stray_style", "missing_source", "code_unpinned", "missing_alt"];
    const activity = docActivity(
      "claude_code",
      "doc_create",
      createInput(),
      wrapResult("claude_code", [
        createdBody({ warnings: codes.map((code) => ({ code, message: `check says ${code}` })) }),
      ]),
    );
    const { container } = await renderUi(<ToolActivityRow activity={activity} searchQuery="" />);
    await flush();
    expect([...container.querySelectorAll("button")].some((b) => b.textContent === "Open anyway")).toBe(false);
    expect(button(container, "Open")).toBeTruthy();
    expect(container.textContent).not.toContain("check says block_schema");
    const toggle = container.querySelector<HTMLButtonElement>('[data-testid="document-card-notes"]')!;
    expect(toggle.textContent).toBe("6 publish notes");
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    await click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(container.textContent).toContain("check says block_schema");
    expect(container.textContent).toContain("check says code_unpinned");
    expect(container.textContent).toContain("and 1 more warning");
  });

  it("treats a code it does not know as a note, not the blocked state", async () => {
    const activity = docActivity(
      "claude_code",
      "doc_create",
      createInput(),
      wrapResult("claude_code", [
        createdBody({ warnings: [{ code: "something_new", message: "a future check" }, { code: "", message: "no code" }] }),
      ]),
    );
    const { container } = await renderUi(<ToolActivityRow activity={activity} searchQuery="" />);
    await flush();
    expect([...container.querySelectorAll("button")].some((b) => b.textContent === "Open anyway")).toBe(false);
    expect(container.querySelector('[data-testid="document-card-notes"]')?.textContent).toBe("2 publish notes");
  });

  it("keeps the blocked state for a host warning that arrives with check notes", async () => {
    const activity = docActivity(
      "claude_code",
      "doc_create",
      createInput(),
      wrapResult("claude_code", [
        createdBody({
          warnings: [
            { code: "missing_alt", message: "an image has no alt text" },
            { code: "blocked_script_host", message: "cdn.plot.ly is not on the allowlist", host: "cdn.plot.ly" },
          ],
        }),
      ]),
    );
    const { container } = await renderUi(<ToolActivityRow activity={activity} searchQuery="" />);
    await flush();
    expect(button(container, "Open anyway")).toBeTruthy();
    expect(container.textContent).toContain("cdn.plot.ly is not on the allowlist");
    expect(container.textContent).not.toContain("an image has no alt text");
    expect(container.querySelector('[data-testid="document-card-notes"]')?.textContent).toBe("1 publish note");
  });

  it("caps the warnings and hosts shown on one card", async () => {
    const warnings = Array.from({ length: 8 }, (_, i) => ({
      code: "blocked_script_host",
      message: `cdn${i}.example.com is not on the allowlist`,
      host: `cdn${i}.example.com`,
    }));
    const activity = docActivity(
      "claude_code",
      "doc_create",
      createInput(),
      wrapResult("claude_code", [createdBody({ warnings })]),
    );
    const { container } = await renderUi(<ToolActivityRow activity={activity} searchQuery="" />);
    await flush();
    expect(container.querySelectorAll("li")).toHaveLength(6);
    expect(container.textContent).toContain("and 3 more warnings");
    expect(container.textContent).toContain("and 3 more hosts");
    expect(container.textContent).not.toContain("cdn5.example.com");
    const allow = [...container.querySelectorAll("button")].filter((b) => b.textContent?.startsWith("Allow "));
    expect(allow).toHaveLength(5);
  });

  it("shows the core's refusal inline", async () => {
    mocks.getDocumentsSettings.mockResolvedValue({ cdn_allowlist: [] });
    mocks.setDocumentsCdnAllowlist.mockRejectedValue("not a host name: cdn.plot.ly");
    const { container } = await renderUi(<ToolActivityRow activity={warned("cdn.plot.ly")} searchQuery="" />);
    await flush();
    await click(button(container, "Allow host"));
    const confirm = [...document.body.querySelectorAll('[role="dialog"] button')].find(
      (b) => b.textContent === "Allow host",
    ) as HTMLButtonElement;
    await click(confirm);
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("not a host name: cdn.plot.ly");
  });

  it("offers no Allow host for a host the allowlist would refuse", async () => {
    const { container } = await renderUi(
      <ToolActivityRow activity={warned("https://evil.example.com/x")} searchQuery="" />,
    );
    await flush();
    expect(container.textContent).toContain("Open anyway");
    expect(container.textContent).toContain("This host can't be allowed.");
    expect([...container.querySelectorAll("button")].some((b) => b.textContent === "Allow host")).toBe(false);
  });
});

describe("conflict card", () => {
  it("names the stale version, then links the retry's compare once it lands", async () => {
    const conflict = docActivity("codex", "doc_edit", editInput(2), wrapResult("codex", [conflictBody(2, 3)], true));
    useAppStore.setState({ toolActivities: { [SESSION_A]: [conflict] } });
    const { container } = await renderUi(
      <ToolActivityRow activity={conflict} sessionId={SESSION_A} searchQuery="" />,
    );
    await flush();
    const card = container.querySelector('[data-testid="document-card"]');
    expect(card?.getAttribute("data-state")).toBe("conflict");
    expect(card?.textContent).toContain("v2 is stale");
    expect(card?.textContent).toContain("Someone saved v3 first");
    expect(container.querySelector("button")).toBeNull();

    const retry = docActivity("codex", "doc_edit", editInput(3), wrapResult("codex", [editedBody({ version: 4 })]));
    await act(async () => {
      useAppStore.setState({ toolActivities: { [SESSION_A]: [conflict, retry] } });
    });
    await click(button(container, "Compare v3 → v4"));
    expect(useAppStore.getState().openDocument).toEqual({ documentId: DOC_ID, version: 4, compareTo: 3 });
  });
});

describe("compact rows", () => {
  it("summarise read tools inside the claudette group without a card", async () => {
    const search = docActivity(
      "claude_code",
      "doc_search",
      '{"query":"checkout"}',
      wrapResult("claude_code", [
        JSON.stringify({ count: 1, results: [{ title: "Checkout latency, 2.3" }], scope: "repo", warnings: [] }),
      ]),
    );
    const { container } = await renderUi(
      <ToolActivitiesSection
        sessionId={SESSION_A}
        toolDisplayMode="inline"
        searchQuery=""
        activities={[search]}
      />,
    );
    expect(container.querySelector('[data-testid="document-card"]')).toBeNull();
    expect(container.textContent).toContain("1 hit · Checkout latency, 2.3");
  });
});
