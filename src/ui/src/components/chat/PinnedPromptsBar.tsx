import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type RefObject,
} from "react";
import { createPortal } from "react-dom";
import { MessageSquarePlus, PenLine, Pin, Send } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import {
  EMPTY_PINNED_PROMPTS,
  mergePinnedPrompts,
} from "../../stores/slices/pinnedPromptsSlice";
import type { PinnedPrompt } from "../../services/tauri";
import { viewportLayoutSize, viewportToFixed } from "../../utils/zoom";
import { MenuItem, MenuSurface } from "../ui";
import {
  pinnedPromptBehaviour,
  splitPinnedPromptPills,
  type PinnedPromptBehaviour,
} from "./pinnedPromptPills";
import styles from "./PinnedPromptsBar.module.css";

interface PinnedPromptsBarProps {
  repoId: string | undefined;
  onUsePinnedPrompt: (prompt: PinnedPrompt) => void;
}

// A pin that opens its own tab is worth calling out: the click has a
// bigger effect than "insert" or "send here" implies.
const TOOLTIP_KEY = {
  "new-chat": "pinned_prompt_tooltip_new_session",
  send: "pinned_prompt_tooltip_auto",
  insert: "pinned_prompt_tooltip_insert",
} as const;

function BehaviourIcon({ behaviour }: { behaviour: PinnedPromptBehaviour }) {
  const Icon =
    behaviour === "new-chat" ? MessageSquarePlus : behaviour === "send" ? Send : PenLine;
  return <Icon size={12} aria-hidden="true" />;
}

/**
 * The pinned-prompts pill bar above the composer.
 *
 * Pills are click-to-use only — adding, editing, and removing prompts now
 * lives in Settings → Pinned Prompts (global) and per-repo settings.
 *
 * Globals appear in every workspace; repo-scoped prompts come first and
 * silently shadow globals with the same display name. The first five show
 * as pills with an icon for what a click does (send, new chat, insert);
 * the rest sit in a "+N" menu, in the same order.
 */
export function PinnedPromptsBar({
  repoId,
  onUsePinnedPrompt,
}: PinnedPromptsBarProps) {
  const { t } = useTranslation("chat");

  // Subscribe to the raw slice arrays. Zustand keeps these references stable
  // until the underlying lists actually change, so the merge below only
  // reruns on real updates — not on every store tick.
  const globalPrompts = useAppStore((s) => s.globalPinnedPrompts);
  const repoPrompts = useAppStore((s) =>
    repoId
      ? (s.repoPinnedPrompts[repoId] ?? EMPTY_PINNED_PROMPTS)
      : EMPTY_PINNED_PROMPTS,
  );
  const loadGlobals = useAppStore((s) => s.loadGlobalPinnedPrompts);
  const loadRepo = useAppStore((s) => s.loadRepoPinnedPrompts);

  const prompts = useMemo(
    () => mergePinnedPrompts(repoPrompts, globalPrompts, repoId ?? null),
    [repoPrompts, globalPrompts, repoId],
  );
  const { pills, overflow } = splitPinnedPromptPills(prompts);
  const [moreOpen, setMoreOpen] = useState(false);
  const moreRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    loadGlobals().catch((e) =>
      console.error("Failed to load global pinned prompts:", e),
    );
  }, [loadGlobals]);

  useEffect(() => {
    if (!repoId) return;
    loadRepo(repoId).catch((e) =>
      console.error("Failed to load repo pinned prompts:", e),
    );
  }, [repoId, loadRepo]);

  if (prompts.length === 0) return null;

  return (
    <div className={styles.bar} role="group" aria-label={t("pinned_prompts_group_aria")}>
      <Pin className={styles.label} size={12} aria-hidden="true" />
      {pills.map((p) => {
        const behaviour = pinnedPromptBehaviour(p);
        return (
          <span key={p.id} className={styles.pill}>
            <button
              type="button"
              className={styles.pillAction}
              onClick={() => onUsePinnedPrompt(p)}
              title={t(TOOLTIP_KEY[behaviour], { name: p.display_name })}
              data-behaviour={behaviour}
            >
              <span className={styles.pillIcon}>
                <BehaviourIcon behaviour={behaviour} />
              </span>
              {p.display_name}
            </button>
          </span>
        );
      })}
      {overflow.length > 0 && (
        <button
          ref={moreRef}
          type="button"
          className={styles.more}
          aria-haspopup="menu"
          aria-expanded={moreOpen}
          aria-label={t("pinned_prompts_more_aria", { count: overflow.length })}
          onClick={(e) => {
            // WebKit doesn't focus a clicked button; focus it so the menu
            // hands focus back here when it closes.
            e.currentTarget.focus();
            setMoreOpen((open) => !open);
          }}
        >
          +{overflow.length}
        </button>
      )}
      {moreOpen && overflow.length > 0 && (
        <PinnedPromptsOverflowMenu
          anchorRef={moreRef}
          prompts={overflow}
          onClose={() => setMoreOpen(false)}
          onUsePinnedPrompt={(p) => {
            setMoreOpen(false);
            onUsePinnedPrompt(p);
          }}
        />
      )}
    </div>
  );
}

function PinnedPromptsOverflowMenu({
  anchorRef,
  prompts,
  onClose,
  onUsePinnedPrompt,
}: {
  anchorRef: RefObject<HTMLButtonElement | null>;
  prompts: readonly PinnedPrompt[];
  onClose: () => void;
  onUsePinnedPrompt: (prompt: PinnedPrompt) => void;
}) {
  const { t } = useTranslation("chat");
  const menuRef = useRef<HTMLDivElement | null>(null);
  const [position, setPosition] = useState<{ x: number; y: number } | null>(null);

  // Open upward from the "+N" button (the composer sits at the bottom),
  // clamped to the viewport's top and right edges.
  useLayoutEffect(() => {
    const rect = anchorRef.current?.getBoundingClientRect();
    if (!rect) return;
    const height = menuRef.current?.offsetHeight ?? 0;
    const width = menuRef.current?.offsetWidth ?? 0;
    const fixed = viewportToFixed(rect.left, rect.top - 4 - height);
    const { width: vw } = viewportLayoutSize();
    setPosition({
      x: Math.max(8, Math.min(fixed.x, vw - width - 8)),
      y: Math.max(8, fixed.y),
    });
  }, [anchorRef]);

  useEffect(() => {
    const onDown = (e: MouseEvent) => {
      const target = e.target as Node | null;
      if (!target) return;
      if (menuRef.current?.contains(target)) return;
      if (anchorRef.current?.contains(target)) return;
      onClose();
    };
    window.addEventListener("mousedown", onDown, true);
    return () => window.removeEventListener("mousedown", onDown, true);
  }, [anchorRef, onClose]);

  return createPortal(
    <MenuSurface
      ref={menuRef}
      aria-label={t("pinned_prompts_group_aria")}
      className={styles.overflowMenu}
      style={{
        left: position?.x ?? 0,
        top: position?.y ?? 0,
        visibility: position ? "visible" : "hidden",
      }}
      onClose={onClose}
      focusOnOpen
      data-testid="pinned-prompts-overflow"
    >
      {prompts.map((p) => {
        const behaviour = pinnedPromptBehaviour(p);
        return (
          <MenuItem
            key={p.id}
            icon={<BehaviourIcon behaviour={behaviour} />}
            title={t(TOOLTIP_KEY[behaviour], { name: p.display_name })}
            onSelect={() => onUsePinnedPrompt(p)}
          >
            {p.display_name}
          </MenuItem>
        );
      })}
    </MenuSurface>,
    document.body,
  );
}
