/**
 * What a rich block needs from the place it is drawn in. The kit never
 * reaches for an app backend, a store or an i18n instance: chat supplies a host
 * backed by them, and a sandboxed document frame supplies one backed by its
 * bridge. Optional members are features the host may not offer; the block
 * hides the control that needs one.
 */
import { createContext, useContext, type ReactNode } from "react";

export type TranslateParams = Record<string, string | number>;

/** A workspace text file as the host reads it. */
export interface HostTextFile {
  content: string | null;
  is_binary: boolean;
  truncated: boolean;
}

export interface CodeExcerptRequest {
  path: string;
  /** Pin to this commit; absent means HEAD. */
  commit?: string;
  from: number;
  to: number;
  /** Also return the diff against this commit. */
  diffFrom?: string;
}

export interface ExcerptLine {
  n: number;
  text: string;
}

/** One line of the diff of the excerpt, as the code-excerpt service returns it. */
export interface ExcerptDiffLine {
  kind: "add" | "remove" | "context";
  /** Line number at the diff's `from` commit; absent for an add. */
  old_n?: number;
  /** Line number at the excerpt's commit; absent for a remove. */
  new_n?: number;
  text: string;
}

export interface CodeExcerpt {
  /** Full sha the lines were read at. */
  commit: string;
  /** Empty when there is no HEAD to compare with (a document): the block
   *  then says nothing about HEAD. */
  head_commit: string;
  lines: ExcerptLine[];
  total_lines: number;
  changed_at_head: boolean;
  /** The same range at HEAD, when it differs. */
  head_lines?: ExcerptLine[];
  exists_at_commit: boolean;
  exists_at_head: boolean;
  /** Present when the request carried `diffFrom`. */
  diff?: { from: string; lines: ExcerptDiffLine[] };
}

/** What Choose hands the host: the option and the block it came from. */
export interface ChooseRequest {
  optionId: string;
  optionName: string;
  caption: string;
}

export interface BlockHost {
  /** Translate a key from the host's `chat` strings. */
  t(key: string, params?: TranslateParams): string;
  /** Read a workspace text file (path rules are already enforced by the parsers). */
  readTextFile(path: string): Promise<HostTextFile>;
  /** Read a workspace image as a `data:` URL. */
  readImage(path: string): Promise<string>;
  /** Read lines of a file at a commit. */
  readCodeExcerpt(request: CodeExcerptRequest): Promise<CodeExcerpt>;
  /** The Choose action. Absent: choice blocks draw without Choose buttons. */
  choose?(request: ChooseRequest): void;
  /** Open a workspace file at a line. Absent: code blocks omit "Open in editor". */
  openFile?(path: string, line: number): void;
  /** The current time, for the plan's today line. */
  now(): Date;
  /** Put text on the clipboard. Absent: blocks omit their copy action. */
  copyText?(text: string): Promise<void>;
}

function interpolate(key: string, params?: TranslateParams): string {
  if (!params) return key;
  const rest = Object.entries(params).map(([k, v]) => `${k}=${v}`);
  return rest.length ? `${key} (${rest.join(", ")})` : key;
}

const unavailable = (what: string) => () => Promise.reject(new Error(`${what} is not available here`));

/** Used when no provider is mounted: keys for text, no file access. */
export const DEFAULT_BLOCK_HOST: BlockHost = {
  t: interpolate,
  readTextFile: unavailable("reading files"),
  readImage: unavailable("reading images"),
  readCodeExcerpt: unavailable("reading code"),
  now: () => new Date(),
};

const BlockHostContext = createContext<BlockHost>(DEFAULT_BLOCK_HOST);

export function BlockHostProvider({ host, children }: { host: BlockHost; children: ReactNode }) {
  return <BlockHostContext.Provider value={host}>{children}</BlockHostContext.Provider>;
}

export function useBlockHost(): BlockHost {
  return useContext(BlockHostContext);
}

/** `useBlockHost().t`, for blocks that only translate. */
export function useBlockT(): BlockHost["t"] {
  return useContext(BlockHostContext).t;
}
