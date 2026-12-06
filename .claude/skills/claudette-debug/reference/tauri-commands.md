# Tauri Commands Reference

All commands are invoked via `window.__CLAUDETTE_INVOKE__('snake_case_name', { camelCaseParams })`. The names below are in camelCase for readability; pass the snake_case form (e.g. `load_initial_data`) to invoke. Registrations are in `src-tauri/src/main.rs` (`generate_handler!`). This is a curated subset.

**Parameter naming**: Rust `snake_case` parameters become JS `camelCase` keys automatically.
For example, `workspace_id: String` in Rust becomes `workspaceId` in the JS invoke call.

## Data

- `loadInitialData()` -> `InitialData { repositories, workspaces, worktree_base_dir, default_branches, last_messages: ChatMessage[], scm_cache, workspace_scm_links, manual_workspace_order_repo_ids }`

## Repository

- `addRepository(path)` -> `Repository`
- `updateRepositorySettings(id, name, icon?, setupScript?, archiveScript?, customInstructions?, branchRenamePreferences?, setupScriptAutoRun, archiveScriptAutoRun, baseBranch?, defaultRemote?)` -> void
- `relinkRepository(id, path)` -> void
- `removeRepository(id)` -> void
- `getRepoConfig(repoId)` -> `RepoConfigInfo`
- `getDefaultBranch(repoId)` -> `string | null`
- `reorderRepositories(ids)` -> void

## Workspace

- `createWorkspace(repoId, name, skipSetup?, inputValues?)` -> `CreateWorkspaceResult { workspace, setup_result }` (`inputValues` is a `Record<string, string>` for the repo's declared required inputs)
- `archiveWorkspace(id, skipArchiveScript?)` -> void
- `restoreWorkspace(id)` -> `string` (worktree path)
- `deleteWorkspace(id)` -> void
- `generateWorkspaceName()` -> `GeneratedWorkspaceName { slug, display, message }`
- `refreshBranches()` -> `[string, string][]` (workspace_id, branch_name pairs)
- `openWorkspaceInTerminal(worktreePath)` -> void

## Slash Commands

- `listSlashCommands(projectPath?, workspaceId?)` -> `SlashCommand[]`
- `recordSlashCommandUsage(workspaceId, commandName)` -> void

## Chat

After the multi-session refactor, chat commands are keyed on `sessionId` (chat session id), not `workspaceId`. Resolve the active session id with the resolveSession preamble in SKILL.md. The `send` action in actions.md shows the store updates to make before invoking.

- `sendChatMessage(sessionId, messageId?, content, mentionedFiles?, permissionLevel?, model?, fastMode?, thinkingEnabled?, planMode?, effort?, chromeEnabled?, disable1mContext?, backendId?, attachments?, scheduledTaskId?)` -> void
- `loadChatHistory(sessionId)` -> `ChatMessage[]`
- `stopAgent(sessionId)` -> void
- `resetAgentSession(sessionId)` -> void

## Checkpoints

Keyed on `sessionId` (chat session id), not `workspaceId`.

- `listCheckpoints(sessionId)` -> `ConversationCheckpoint[]`
- `rollbackToCheckpoint(sessionId, checkpointId, restoreFiles)` -> `ChatMessage[]`
- `clearConversation(sessionId, restoreFiles)` -> `ChatMessage[]`
- `saveTurnToolActivities(checkpointId, messageCount, activities)` -> void
- `loadCompletedTurns(sessionId)` -> `CompletedTurnData[]`

## Plan

- `readPlanFile(path)` -> `string` (file content)
- `readAgentManagedFile(path)` -> `FileContent` (allow-listed agent file: plans, memory; absolute path in, rejects anything outside the allow-list)

## Diff

- `loadDiffFiles(workspaceId)` -> `DiffFilesResult { files, merge_base }`
- `loadFileDiff(worktreePath, mergeBase, filePath, diffLayer?)` -> `FileDiff`
- `computeWorkspaceMergeBase(workspaceId)` -> string  (lightweight: returns just the merge-base SHA, no file list)
- `revertFile(worktreePath, mergeBase, filePath, status)` -> void

## Terminal

- `createTerminalTab(workspaceId)` -> `TerminalTab`
- `deleteTerminalTab(id)` -> void
- `listTerminalTabs(workspaceId)` -> `TerminalTab[]`

## PTY

- `spawnPty(workingDir, workspaceName, workspaceId, rootPath, defaultBranch, branchName)` -> `number` (pty_id)
- `writePty(ptyId, data)` -> void (`data` is a byte array)
- `resizePty(ptyId, cols, rows)` -> void
- `interruptPtyForeground(ptyId)` -> void
- `closePty(ptyId)` -> void
- `detectShell()` -> `string`

## Settings

- `getAppSetting(key)` -> `string | null`
- `setAppSetting(key, value)` -> void
- `listUserThemes()` -> `ThemeDefinition[]`

## Remote

- `listRemoteConnections()` -> `RemoteConnectionInfo[]`
- `pairWithServer(host, port, pairingToken, expectedFingerprintPrefix?)` -> `PairResult`
- `connectRemote(id)` -> `RemoteInitialData | null`
- `disconnectRemote(id)` -> void
- `removeRemoteConnection(id)` -> `RemoveResult`
- `listDiscoveredServers()` -> `DiscoveredServer[]`
- `addRemoteConnection(connectionString)` -> `PairResult`
- `sendRemoteCommand(connectionId, method, params)` -> `unknown`

## Local Server

- `startLocalServer()` -> `LocalServerInfo { running, connection_string }`
- `stopLocalServer()` -> void
- `getLocalServerStatus()` -> `LocalServerInfo`

## Debug (dev builds only)

- `debugEvalJs(js)` -> `string` (eval result)
- `debugEvalResult(requestId, data)` -> void (callback for eval results)
