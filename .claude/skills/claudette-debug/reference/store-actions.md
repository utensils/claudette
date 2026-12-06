# Zustand Store Actions: non-obvious semantics

All actions are on `window.__CLAUDETTE_STORE__.getState()`.

**Primary source:** `discover actions` and `discover state` (see actions.md) list every action and key from the running app. This file covers only what those lists don't tell you: which id an action is keyed on, and signatures that are easy to get wrong. The slices are in `src/ui/src/stores/slices/`.

## Keying: session id vs workspace id

Parameters named `wsId` in some slice signatures are **chat session ids** in practice. Callers pass `sessionId`.

| Keyed by **chat session id** | Keyed by **workspace id** |
|---|---|
| chat: `setChatMessages`, `addChatMessage`, `setStreamingContent`, `appendStreamingContent`, `appendStreamingThinking`, `setShowThinkingBlocks` | `updateWorkspace`, `selectWorkspace`, `removeWorkspace` |
| tools/turns: `setToolActivities`, `addToolActivity`, `updateToolActivity`, `appendToolActivityInput`, `finalizeTurn`, `hydrateCompletedTurns`, `setCompletedTurns`, `toggleCompletedTurn` | `markWorkspaceAsUnread`, `clearUnreadCompletion` |
| prompts: `setAgentQuestion`/`clearAgentQuestion`, `setPlanApproval`/`clearPlanApproval`, `setAgentApproval`/`clearAgentApproval` | `setPromptStartTime`, `clearPromptStartTime` |
| queue: `setQueuedMessage`, `updateQueuedMessage`, `removeQueuedMessage`, `clearQueuedMessage`, `setQueuedMessageAutoDispatchPaused` | terminal: `setTerminalTabs`, `addTerminalTab`, `removeTerminalTab`, `setActiveTerminalTab` |
| `setCheckpoints`, `addCheckpoint`, `rollbackConversation` (first arg) | diff/file tabs: `openDiffTab`, `closeDiffTab`, `openFileTab`, … |
| toolbar: `setSelectedModel`, `setFastMode`, `setThinkingEnabled`, `setPlanMode`, `setEffortLevel`, `setChromeEnabled`, `setPermissionLevel` | `setSlashCommands` |
| `updateChatSession(sessionId, partial)`, `removeChatSession(sessionId)` | `setSessionsForWorkspace(wsId, sessions)`, `selectSession(workspaceId, sessionId)` |

`ChatSession.agent_status` (`"Idle" | "Running" | "IdleWithBackground" | "Stopped"`) and `Workspace.agent_status` are separate. A turn start sets both (see `send` in actions.md).

## Signatures that are easy to get wrong

- `setAgentQuestion({ sessionId, toolUseId, questions })`
- `setPlanApproval({ sessionId, toolUseId, planFilePath, allowedPrompts, source?, planContent? })`
- `setQueuedMessage(sessionId, content, mentionedFiles?, attachments?)` appends to the queue. `queuedMessages[sessionId]` is an **array**.
- `rollbackConversation(sessionId, workspaceId, checkpointId, messages)`
- `finalizeTurn(sessionId, messageCount, turnId?, durationMs?, inputTokens?, outputTokens?, cacheReadTokens?, cacheCreationTokens?)` moves live tool activities into `completedTurns`.
- `setSelectedModel(sessionId, model, providerId?)`
- `setDiffFiles(files, mergeBase, stagedFiles?, commits?)`. `setDiffMergeBase(sha)` updates only the merge base.
- `setDiffSelectedFile(path, layer?)`
- `setActiveTerminalTab(wsId, tabId | null)`. `activeTerminalTabId` is a per-workspace map.
- `addChatMessage(sessionId, message, { persisted? })`
- `setMetaKeyHeld(held)` drives the hotkey badges (used by `hotkeys on`).
- `openModal(name, data?)` / `closeModal()`
- `setEditorGitGutterBase(value)` updates only the store; the caller persists it to app settings.
- `unreadCompletions` is a `Set` of workspace ids. Serialize it with `[...set]`.

Calling a setter only changes store state. It doesn't call the backend or persist anything. To change persisted data, use the Tauri command (tauri-commands.md) and let the app's event handlers update the store.
