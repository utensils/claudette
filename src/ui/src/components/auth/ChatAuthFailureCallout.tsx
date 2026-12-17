import { useCallback, useEffect, useMemo, useRef } from "react";
import { useAppStore } from "../../stores/useAppStore";
import i18n from "../../i18n";
import { ClaudeCodeAuthPanelView } from "./ClaudeCodeAuthPanel";
import {
  type AuthErrorProvider,
  classifyAuthError,
  useAntigravityAuthLogin,
  useClaudeAuthLogin,
  useClaudeAuthRecovery,
  useCodexAuthLogin,
} from "./claudeAuth";
import { claudeSignInTarget, useWorkspaceClaudeAccount } from "./claudeAccountChoice";

export function ChatAuthFailureCallout({
  error,
  messageId,
  autoStartKey = null,
  autoStartedKey = null,
  onAutoStarted,
}: {
  error?: string | null;
  messageId?: string | null;
  autoStartKey?: number | null;
  autoStartedKey?: number | null;
  onAutoStarted?: (key: number) => void;
}) {
  // Pick the sign-in controller that matches the error's harness, not
  // the workspace's *currently selected* provider — the error string is
  // the authoritative signal (a Codex turn failed → show Codex
  // recovery), and reading from settings would drift if the user
  // switched providers between the failure and the callout render.
  const provider: AuthErrorProvider = error
    ? (classifyAuthError(error) ?? "claude")
    : "claude";
  const setClaudeAuthFailure = useAppStore((s) => s.setClaudeAuthFailure);
  const closeChatAuthLoginPanel = useAppStore(
    (s) => s.closeChatAuthLoginPanel,
  );
  const { markAuthRecovered, validateAuthLoginSuccess } = useClaudeAuthRecovery();
  // A workspace running as one of Claudette's extra Claude accounts signs
  // that account back in, not the system login.
  const workspaceId = useAppStore((s) => s.selectedWorkspaceId);
  const repoId = useAppStore(
    (s) => s.workspaces.find((w) => w.id === s.selectedWorkspaceId)?.repository_id ?? null,
  );
  const signInTarget = claudeSignInTarget(useWorkspaceClaudeAccount(workspaceId, repoId));
  const claudeAccountId = signInTarget.kind === "ready" ? signInTarget.accountId : null;
  // Only the Claude flow depends on the account; Codex and Antigravity can
  // start straight away.
  const signInBlocked = provider === "claude" && signInTarget.kind !== "ready";
  // Both hooks must be called unconditionally — React rules-of-hooks.
  // The unused controller stays inert (idle authState, never invoked).
  const claudeController = useClaudeAuthLogin({
    accountId: claudeAccountId,
    onSuccess: async () => {
      await validateAuthLoginSuccess(claudeAccountId);
    },
  });
  const codexController = useCodexAuthLogin({
    onSuccess: markAuthRecovered,
  });
  const antigravityController = useAntigravityAuthLogin({
    onSuccess: markAuthRecovered,
  });
  const controller =
    provider === "codex"
      ? codexController
      : provider === "antigravity"
        ? antigravityController
        : claudeController;
  const {
    authState,
    startAuthLogin: startControllerAuthLogin,
    cancelAuthLogin,
    submitAuthCode,
  } = controller;
  const startedKeyRef = useRef<number | null>(null);

  const signInTargetError = signInTarget.kind === "error" ? signInTarget.error : null;
  const startAuthLogin = useCallback(async () => {
    if (signInTargetError !== null && provider === "claude") {
      // Never fall back to the system login: the user would sign in as one
      // account and overwrite another's login.
      useAppStore.getState().addToast(i18n.t("chat:claude_account_lookup_failed"));
      return;
    }
    if (signInBlocked) return;
    if (messageId && error) {
      setClaudeAuthFailure({ messageId, error });
    }
    await startControllerAuthLogin();
  }, [
    error,
    messageId,
    provider,
    setClaudeAuthFailure,
    signInBlocked,
    signInTargetError,
    startControllerAuthLogin,
  ]);

  const cancelChatAuthLogin = useCallback(async () => {
    try {
      await cancelAuthLogin();
    } finally {
      closeChatAuthLoginPanel();
    }
  }, [cancelAuthLogin, closeChatAuthLoginPanel]);

  useEffect(() => {
    if (
      autoStartKey === null ||
      autoStartedKey === autoStartKey ||
      startedKeyRef.current === autoStartKey ||
      // Wait until the workspace's Claude account is known (or known to be
      // unknowable, which startAuthLogin reports).
      (signInBlocked && signInTargetError === null)
    ) {
      return;
    }
    startedKeyRef.current = autoStartKey;
    onAutoStarted?.(autoStartKey);
    void startAuthLogin();
  }, [autoStartedKey, autoStartKey, onAutoStarted, signInBlocked, signInTargetError, startAuthLogin]);

  useEffect(() => {
    if (authState.status === "success") {
      closeChatAuthLoginPanel();
    }
  }, [authState.status, closeChatAuthLoginPanel]);

  const chatController = useMemo(
    () => ({
      authState,
      cancelAuthLogin: cancelChatAuthLogin,
      submitAuthCode,
      startAuthLogin,
    }),
    [authState, cancelChatAuthLogin, startAuthLogin, submitAuthCode],
  );

  return (
    <ClaudeCodeAuthPanelView
      controller={chatController}
      error={error}
      showDescription={false}
      provider={provider}
    />
  );
}
