// @vitest-environment happy-dom

// The new blocks as the transcript draws them: markdown routing (D16 for old
// transcripts), the chat host's Choose, code excerpt and open-in-editor.

import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  enabled: true,
  readWorkspaceCodeExcerpt: vi.fn(),
  readWorkspaceFile: vi.fn(),
  readWorkspaceFileBytes: vi.fn(),
}));

vi.mock("./useRichBlocksEnabled", () => ({ useRichBlocksEnabled: () => mocks.enabled }));
vi.mock("../../../services/tauri", () => ({
  readWorkspaceCodeExcerpt: mocks.readWorkspaceCodeExcerpt,
  readWorkspaceFile: mocks.readWorkspaceFile,
  readWorkspaceFileBytes: mocks.readWorkspaceFileBytes,
  openUrl: vi.fn(),
  openInEditor: vi.fn(),
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: vi.fn() }));
vi.mock("../../../utils/highlight", () => ({
  getCachedHighlight: vi.fn(() => null),
  highlightCode: vi.fn(() => Promise.resolve(null)),
}));

import "../../../i18n";
import { StreamingContext } from "../StreamingContext";
import { MessageMarkdown } from "../MessageMarkdown";
import { useAppStore } from "../../../stores/useAppStore";
import { CHAT_RICH_BLOCK_KINDS, isRichBlockKind } from "./types";
import { ChooseAvailableContext } from "./ChooseAvailableContext";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const WS = "ws-1";
const SESSION = "session-1";

const roots: Root[] = [];
const containers: HTMLElement[] = [];

async function render(node: ReactNode): Promise<HTMLElement> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  roots.push(root);
  containers.push(container);
  await act(async () => {
    root.render(node);
  });
  return container;
}

async function click(el: Element | null | undefined) {
  if (!el) throw new Error("element not found");
  await act(async () => {
    el.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
  });
}

const fence = (lang: string, body: unknown): string =>
  `Intro\n\n\`\`\`${lang}\n${typeof body === "string" ? body : JSON.stringify(body)}\n\`\`\`\n`;

const markdown = (content: string, streaming = false) => (
  <StreamingContext.Provider value={streaming}>
    <MessageMarkdown content={content} />
  </StreamingContext.Provider>
);

beforeEach(() => {
  mocks.enabled = true;
  mocks.readWorkspaceCodeExcerpt.mockReset();
  useAppStore.setState({
    selectedWorkspaceId: WS,
    selectedSessionIdByWorkspaceId: { [WS]: SESSION },
    composerDocRefs: {},
    fileTabsByWorkspace: {},
    activeFileTabByWorkspace: {},
    fileRevealTargetByWorkspace: {},
  });
});

afterEach(async () => {
  for (const root of roots.splice(0).reverse()) {
    await act(async () => root.unmount());
  }
  for (const c of containers.splice(0)) c.remove();
});

const CHOICE = {
  caption: "Missed runs · three options",
  criteria: ["Runs after sleep", "Duplicate risk"],
  options: [
    { id: "A", name: "Skip missed", cells: ["Lost", "None"] },
    { id: "B", name: "Catch up once", recommended: true, cells: ["One catch-up", "Low"] },
  ],
};

describe("which fences the chat draws", () => {
  it("admits every kind the kit knows", () => {
    for (const kind of ["callout", "choice", "decision", "plan", "compare", "annotate", "code"]) {
      expect(isRichBlockKind(kind)).toBe(true);
    }
    expect(CHAT_RICH_BLOCK_KINDS).toHaveLength(11);
    expect(isRichBlockKind("json")).toBe(false);
  });

  it("draws the new text blocks", async () => {
    const c = await render(
      markdown(
        [
          fence("callout", { kind: "ask", text: "Which one?", by: "Friday" }),
          fence("choice", CHOICE),
          fence("decision", { decided: "B", because: "no helper to sign" }),
          fence("plan", { caption: "This week", unit: "day", steps: [{ name: "Catch up", start: "Mon", days: 2 }] }),
        ].join("\n"),
      ),
    );
    for (const kind of ["callout", "choice", "decision", "plan"]) {
      expect(c.querySelector(`[data-rich-block='${kind}']`), kind).toBeTruthy();
    }
    expect(c.querySelector("pre")).toBeNull();
  });

  it("draws them as code blocks when Draw data blocks is off", async () => {
    mocks.enabled = false;
    const c = await render(markdown(fence("choice", CHOICE)));
    expect(c.querySelector("[data-rich-block]")).toBeNull();
    expect(c.querySelector("pre code.language-choice")).toBeTruthy();
  });
});

describe("old transcripts keep their plain code blocks (D16)", () => {
  const RUST = 'fn main() {\n    println!("hello");\n}\n';
  const PROSE = "1. Read the config\n2. Change the timeout\n3. Run the tests";
  const cases: Record<string, [string, string]> = {
    "a plan fence of prose": ["plan", PROSE],
    "a code fence of source": ["code", RUST],
    "a code fence holding unrelated JSON": ["code", '{"name":"claudette","version":"1.0.0","scripts":{"dev":"vite"}}'],
    "a plan fence holding unrelated JSON": ["plan", '{"goal":"ship","owner":"me"}'],
    "a code fence holding a JSON array": ["code", "[1, 2, 3]"],
    "a code fence holding a JSON string": ["code", '"just a string"'],
    "a plan fence cut off mid-JSON": ["plan", '{"caption":"x","steps":[{"name":'],
  };

  for (const streaming of [true, false]) {
    for (const [name, [lang, body]] of Object.entries(cases)) {
      it(`renders ${name} as a plain code block ${streaming ? "while streaming" : "once settled"}`, async () => {
        const c = await render(markdown(fence(lang, body), streaming));
        expect(c.querySelector("[data-rich-block]")).toBeNull();
        expect(c.querySelector("[role='alert']")).toBeNull();
        expect(c.querySelector("[aria-busy]")).toBeNull();
        const code = c.querySelector(`pre code.language-${lang}`);
        expect(code?.textContent).toContain(body.split("\n")[0]);
      });
    }
  }

  const NOT_JSON = "Which one do you prefer? I think the second.\n\nIt is simpler.";
  for (const lang of ["code", "plan"]) {
    for (const streaming of [true, false]) {
      it(`renders a ${lang} fence that is not JSON as a plain code block ${streaming ? "while streaming" : "once settled"}`, async () => {
        const c = await render(markdown(fence(lang, NOT_JSON), streaming));
        expect(c.querySelector("[data-rich-block]")).toBeNull();
        expect(c.querySelector("[role='alert']")).toBeNull();
        expect(c.querySelector("[aria-busy]")).toBeNull();
        expect(c.querySelector(`pre code.language-${lang}`)?.textContent).toContain("Which one");
      });
    }
  }

  for (const lang of ["callout", "choice", "decision", "compare", "annotate"]) {
    it(`surfaces a non-JSON ${lang} fence as an error card once settled (skeleton while streaming)`, async () => {
      const drawing = await render(markdown(fence(lang, NOT_JSON), true));
      expect(drawing.querySelector("[aria-busy='true']")).toBeTruthy();
      expect(drawing.querySelector("[role='alert']")).toBeNull();

      const settled = await render(markdown(fence(lang, NOT_JSON), false));
      expect(settled.querySelector("[role='alert']")?.textContent).toContain("Not valid JSON");
      expect(settled.querySelector(`pre code.language-${lang}`)?.textContent).toContain("Which one");
    });
  }

  for (const lang of ["callout", "choice", "decision", "compare", "annotate", "code", "plan"]) {
    it(`still shows the error card for ${lang} JSON that fails its schema`, async () => {
      const c = await render(markdown(fence(lang, { nonsense: true })));
      if (lang === "code" || lang === "plan") {
        // These two stay plain until the object names `path` / `steps`.
        expect(c.querySelector("[data-rich-block]")).toBeNull();
      } else {
        expect(c.querySelector("[role='alert']")).toBeTruthy();
      }
    });
  }

  it("keeps the error card for the four original kinds with a body that is not JSON", async () => {
    for (const lang of ["metrics", "chart", "table", "status"]) {
      const c = await render(markdown(fence(lang, NOT_JSON)));
      expect(c.querySelector("[role='alert']")?.textContent, lang).toContain("Not valid JSON");
    }
  });

  it("still shows an error card for a code fence that names a path but is not valid", async () => {
    const c = await render(markdown(fence("code", { path: "src/a.rs" })));
    expect(c.querySelector("[role='alert']")).toBeTruthy();
  });
});

describe("Choose", () => {
  it("adds the pick to the session's composer and sends nothing", async () => {
    const c = await render(markdown(fence("choice", CHOICE)));
    await click(c.querySelector("[data-choose='B']"));
    const pills = useAppStore.getState().composerDocRefs[SESSION] ?? [];
    expect(pills).toHaveLength(1);
    expect(pills[0]).toMatchObject({
      optionId: "B",
      optionName: "Catch up once",
      caption: "Missed runs · three options",
    });
  });

  it("replaces the earlier pick of the same block", async () => {
    const c = await render(markdown(fence("choice", CHOICE)));
    await click(c.querySelector("[data-choose='A']"));
    await click(c.querySelector("[data-choose='B']"));
    const pills = useAppStore.getState().composerDocRefs[SESSION] ?? [];
    expect(pills.map((p) => ("optionId" in p ? p.optionId : null))).toEqual(["B"]);
  });

  it("offers no Choose buttons where no composer is on screen (Files preview)", async () => {
    const c = await render(
      <ChooseAvailableContext.Provider value={false}>{markdown(fence("choice", CHOICE))}</ChooseAvailableContext.Provider>,
    );
    expect(c.querySelector("[data-rich-block='choice']")).toBeTruthy();
    expect(c.querySelector("[data-choose]")).toBeNull();
  });

  it("offers no Choose buttons without a session to write to", async () => {
    useAppStore.setState({ selectedSessionIdByWorkspaceId: {} });
    const c = await render(markdown(fence("choice", CHOICE)));
    expect(c.querySelector("[data-rich-block='choice']")).toBeTruthy();
    expect(c.querySelector("[data-choose]")).toBeNull();
  });
});

describe("code blocks", () => {
  const SPEC = { path: "src/tick.rs", commit: "3f9c2a1", lines: [41, 43], highlight: [42, 42] };
  const EXCERPT = {
    commit: "3f9c2a1deadbeef3f9c2a1deadbeef3f9c2a1dea",
    head_commit: "aaaaaaa0000000aaaaaaa0000000aaaaaaa00000",
    lines: [
      { n: 41, text: "fn tick() {" },
      { n: 42, text: "    old();" },
      { n: 43, text: "}" },
    ],
    total_lines: 90,
    changed_at_head: true,
    head_lines: [
      { n: 41, text: "fn tick() {" },
      { n: 42, text: "    fresh();" },
      { n: 43, text: "}" },
    ],
    exists_at_commit: true,
    exists_at_head: true,
  };

  it("reads the excerpt through the selected workspace only", async () => {
    mocks.readWorkspaceCodeExcerpt.mockResolvedValue(EXCERPT);
    const c = await render(markdown(fence("code", { ...SPEC, diff: { from: "abcdef0" } })));
    expect(mocks.readWorkspaceCodeExcerpt).toHaveBeenCalledWith(WS, "src/tick.rs", 41, 43, {
      commit: "3f9c2a1",
      diffFrom: "abcdef0",
    });
    expect(c.querySelector("figcaption")?.textContent).toContain("src/tick.rs");
  });

  it("opens the file tab at the first highlighted line", async () => {
    mocks.readWorkspaceCodeExcerpt.mockResolvedValue(EXCERPT);
    const c = await render(markdown(fence("code", SPEC)));
    const open = Array.from(c.querySelectorAll("button")).find((b) => b.textContent === "Open in editor");
    await click(open);
    const s = useAppStore.getState();
    expect(s.fileTabsByWorkspace[WS]).toEqual(["src/tick.rs"]);
    expect(s.activeFileTabByWorkspace[WS]).toBe("src/tick.rs");
    expect(s.fileRevealTargetByWorkspace[WS]).toMatchObject({ path: "src/tick.rs", startLine: 42 });
  });

  it("swaps to the lines at HEAD with show current", async () => {
    mocks.readWorkspaceCodeExcerpt.mockResolvedValue(EXCERPT);
    const c = await render(markdown(fence("code", SPEC)));
    expect(c.textContent).toContain("old();");
    await click(Array.from(c.querySelectorAll("button")).find((b) => b.textContent === "show current"));
    expect(c.textContent).toContain("fresh();");
    expect(c.textContent).not.toContain("old();");
  });

  it("shows the error frame, not a thrown error, when there is no workspace to read from", async () => {
    useAppStore.setState({ selectedWorkspaceId: null });
    const c = await render(markdown(fence("code", SPEC)));
    expect(mocks.readWorkspaceCodeExcerpt).not.toHaveBeenCalled();
    expect(c.querySelector("[data-rich-block='code'][data-rich-block-state='error']")).toBeTruthy();
  });

  it("shows the error frame when the service rejects", async () => {
    mocks.readWorkspaceCodeExcerpt.mockRejectedValue("CODE_EXCERPT_UNKNOWN_COMMIT: nope");
    const c = await render(markdown(fence("code", SPEC)));
    expect(c.querySelector("[data-rich-block='code'][data-rich-block-state='error']")).toBeTruthy();
  });
});
