import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { approveRepositoryBot } from "../../../services/tauri";
import type { Bot, BotPermission, ListedBot } from "../../../types/bots";
import type { RecipeAgent } from "../../../types/factory";
import { factoryErrorCode, factoryErrorMessage } from "../../../utils/factoryError";
import { useModelRegistry } from "../../chat/useModelRegistry";
import { agentDisplay, modelOptions } from "../../factory/recipe/recipeModel";
import { Modal } from "../../modals/Modal";
import { Button } from "../../ui";
import { BotAccessField } from "./BotAccessField";
import {
  DEFAULT_TIMEOUT_MINUTES,
  isRaised,
  levelsUpTo,
  lowerOf,
  needsConfirmation,
  promptParts,
} from "./botModel";
import styles from "./Bots.module.css";

interface BotDetailsDialogProps {
  listed: ListedBot & { bot: Bot };
  /** Set when the owner can approve this bot: a usable repository bot. */
  approve?: {
    repositoryId: string;
    repositoryName: string;
    fingerprint: string;
    onApproved: () => void;
    /** The bot is no longer the one shown: load it again. Resolves to what went wrong, or `null`. */
    onChanged: () => Promise<string | null>;
  };
  onClose: () => void;
}

const FOCUSABLE = 'button, input, select, textarea, a[href], [tabindex="0"]';

function keepTabInside(e: KeyboardEvent<HTMLElement>) {
  if (e.key !== "Tab") return;
  const items = [...e.currentTarget.querySelectorAll<HTMLElement>(FOCUSABLE)];
  if (items.length === 0) return;
  const first = items[0];
  const last = items[items.length - 1];
  const active = document.activeElement;
  if (e.shiftKey && (active === first || active === e.currentTarget)) {
    e.preventDefault();
    last.focus();
  } else if (!e.shiftKey && active === last) {
    e.preventDefault();
    first.focus();
  }
}

/**
 * Everything a read-only bot is set up to do, and for a repository bot the
 * owner's approval of exactly that. Nothing is granted by opening it, and
 * the access offered starts at read-only review whatever the bot asks for.
 */
export function BotDetailsDialog({ listed, approve, onClose }: BotDetailsDialogProps) {
  const { t } = useTranslation("settings");
  const { t: tRecipe } = useTranslation("factoryRecipe");
  const registry = useModelRegistry();
  const options = useMemo(() => modelOptions(registry, tRecipe("agent.default_model")), [registry, tRecipe]);
  const { bot } = listed;
  const granted = listed.approval === "approved" ? listed.access : null;
  const startAccess = granted ?? lowerOf(bot.permission, "review");
  const [access, setAccess] = useState<BotPermission>(startAccess);
  const [confirmed, setConfirmed] = useState(false);
  const [showProblem, setShowProblem] = useState(false);
  const [changed, setChanged] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const body = useRef<HTMLDivElement>(null);

  // Choices made about other content do not carry over to this one.
  const [shown, setShown] = useState(listed.fingerprint);
  if (shown !== listed.fingerprint) {
    setShown(listed.fingerprint);
    setAccess(startAccess);
    setConfirmed(false);
    setShowProblem(false);
  }

  useEffect(() => body.current?.focus(), []);

  const mustConfirm = needsConfirmation(access, granted ?? "review");
  const agentText = (agent: RecipeAgent) => {
    const name = agentDisplay(agent, options, tRecipe("agent.app_default"));
    return agent.effort ? `${name} · ${agent.effort}` : name;
  };
  const parts = promptParts(bot.instructions);
  const byName = parts.some((p) => p.kind === "skill" || p.kind === "command");

  const submit = async () => {
    if (!approve || busy) return;
    setError(null);
    if (mustConfirm && !confirmed) {
      setShowProblem(true);
      body.current?.querySelector<HTMLElement>('[data-field="access.confirm"]')?.focus();
      return;
    }
    setBusy(true);
    try {
      await approveRepositoryBot(approve.repositoryId, listed.handle, approve.fingerprint, access);
      approve.onApproved();
    } catch (err) {
      if (factoryErrorCode(err) === "bot_changed") {
        const failure = await approve.onChanged();
        setChanged(failure === null);
        if (failure !== null) {
          setError(failure);
          return;
        }
        body.current?.focus();
        body.current?.scrollIntoView?.({ block: "start" });
      } else {
        setError(factoryErrorMessage(err));
      }
    } finally {
      setBusy(false);
    }
  };

  const title = bot.name || listed.handle;
  return (
    <Modal title={approve ? t("bots_review_title", { name: title }) : title} onClose={onClose} wide>
      <div
        ref={body}
        className={styles.dialog}
        tabIndex={-1}
        role="group"
        aria-label={title}
        data-testid="bot-details"
        onKeyDown={keepTabInside}
      >
        {changed ? (
          <p role="alert" className={styles.notice}>
            {t("bots_review_changed_now")}
          </p>
        ) : (
          listed.approval === "outdated" && <p className={styles.notice}>{t("bots_review_outdated")}</p>
        )}
        {approve && <p className={styles.hint}>{t("bots_review_intro", { repository: approve.repositoryName })}</p>}

        <section className={styles.instructions} aria-label={t("bots_instructions")} data-field="details.instructions">
          <h4 className={styles.label}>{t("bots_instructions")}</h4>
          {parts.map(({ kind, text }) => (
            <div key={kind}>
              <span className={styles.hint}>{t(`bots_part_${kind}`)}</span>
              <pre className={styles.instructionText} tabIndex={0}>
                {text}
              </pre>
            </div>
          ))}
          {approve && byName && <p className={styles.notice}>{t("bots_review_by_name")}</p>}
        </section>

        <dl className={styles.details}>
          <dt>{t("bots_handle")}</dt>
          <dd className={styles.mono}>{listed.handle}</dd>
          {bot.purpose && (
            <>
              <dt>{t("bots_purpose")}</dt>
              <dd>{bot.purpose}</dd>
            </>
          )}
          <dt>{t("bots_agent")}</dt>
          <dd>{agentText(bot.agent)}</dd>
          {bot.fallback.length > 0 && (
            <>
              <dt>{t("bots_fallback")}</dt>
              <dd>{bot.fallback.map(agentText).join(", ")}</dd>
            </>
          )}
          <dt>{approve ? t("bots_access_requested") : t("bots_access")}</dt>
          <dd data-field="details.access">
            {t(`bots_access_${bot.permission}`)}
            <span className={styles.choiceText}>{t(`bots_access_${bot.permission}_desc`)}</span>
          </dd>
          <dt>{t("bots_answer")}</dt>
          <dd>{t(`bots_answer_${bot.answer_format}`)}</dd>
          <dt>{t("bots_timeout")}</dt>
          <dd className={styles.mono}>{bot.timeout_minutes ?? DEFAULT_TIMEOUT_MINUTES}</dd>
        </dl>

        {approve && (
          <BotAccessField
            legend={t("bots_access_grant")}
            hint={isRaised(bot.permission) ? t("bots_access_grant_hint") : undefined}
            levels={levelsUpTo(bot.permission)}
            value={access}
            onChange={(next) => {
              setAccess(next);
              setConfirmed(false);
              setShowProblem(false);
            }}
            mustConfirm={mustConfirm}
            confirmed={confirmed}
            onConfirm={setConfirmed}
            error={showProblem && !confirmed ? t("bots_error_access_unconfirmed") : null}
          />
        )}
        {error && (
          <p role="alert" className={styles.fieldError}>
            {t("bots_approve_failed", { message: error })}
          </p>
        )}
        <div className={styles.foot}>
          {approve && (
            <Button variant="primary" data-field="approve" aria-disabled={busy} onClick={() => void submit()}>
              {granted === null ? t("bots_approve") : t("bots_approve_update")}
            </Button>
          )}
          <Button data-field="details.close" onClick={onClose}>
            {approve ? t("bots_cancel") : t("bots_close")}
          </Button>
        </div>
      </div>
    </Modal>
  );
}
