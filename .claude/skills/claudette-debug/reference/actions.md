# Action JS

The full JS behind each `/claudette-debug` action. Run each block with `${CLAUDE_SKILL_DIR}/scripts/debug-eval.sh`.

Chat state is keyed by **chat session id**. Blocks that touch chat state start with the resolveSession preamble from SKILL.md.

## `discover actions`

Runtime introspection, so it always reflects the running app.

```bash
${CLAUDE_SKILL_DIR}/scripts/debug-eval.sh <<'JS'
const s = window.__CLAUDETTE_STORE__.getState();
return Object.entries(s)
  .filter(([, v]) => typeof v === 'function')
  .map(([name, fn]) => {
    const match = fn.toString().match(/^\(([^)]*)\)/);
    return name + '(' + (match ? match[1].trim() : '') + ')';
  })
  .sort()
  .join('\n');
JS
```

## `discover state`

```bash
${CLAUDE_SKILL_DIR}/scripts/debug-eval.sh <<'JS'
const s = window.__CLAUDETTE_STORE__.getState();
return Object.entries(s)
  .filter(([, v]) => typeof v !== 'function')
  .map(([k, v]) => {
    const type = Array.isArray(v) ? 'array' : v instanceof Set ? 'Set' : v === null ? 'null' : typeof v;
    const size = Array.isArray(v) ? v.length : v instanceof Set ? v.size : v && typeof v === 'object' ? Object.keys(v).length : null;
    const preview = JSON.stringify(v, (_, val) => val instanceof Set ? [...val] : val);
    return k + ': ' + type + (size !== null ? ' (' + size + ')' : '') + ' = ' + (preview || 'undefined').substring(0, 80);
  })
  .sort()
  .join('\n');
JS
```

## `status`

```bash
${CLAUDE_SKILL_DIR}/scripts/debug-eval.sh <<'JS'
const s = window.__CLAUDETTE_STORE__.getState();
const wsId = s.selectedWorkspaceId;
const sid = wsId ? (s.selectedSessionIdByWorkspaceId?.[wsId] ?? s.sessionsByWorkspace?.[wsId]?.[0]?.id) : null;
const session = wsId ? (s.sessionsByWorkspace?.[wsId] || []).find(x => x.id === sid) : null;
const ws = s.workspaces.find(w => w.id === wsId);
if (!wsId) return { error: 'no workspace selected' };
if (!sid) return { error: 'no chat session for workspace', workspace: ws?.name };
const msgs = s.chatMessages[sid] || [];
const stream = s.streamingContent[sid] || '';
const thinking = s.streamingThinking[sid] || '';
const acts = s.toolActivities[sid] || [];
const turns = s.completedTurns[sid] || [];
const last = acts[acts.length - 1];
const c = document.querySelector('[class*="messages_"]');
const gap = c ? Math.round(c.scrollHeight - c.scrollTop - c.clientHeight) : -1;
const running = session?.agent_status === 'Running' || stream.length > 0 || acts.length > 0 || thinking.length > 0;
return {
  workspace: ws?.name,
  session: session?.name,
  sessionId: sid,
  agentStatus: running ? 'Running' : (session?.agent_status ?? ws?.agent_status),
  workspaceAgentStatus: ws?.agent_status,
  messageCount: msgs.length,
  lastMessageRole: msgs[msgs.length - 1]?.role,
  streaming: stream.length > 0,
  streamingLength: stream.length,
  activeTools: acts.length,
  lastTool: last ? last.toolName + ': ' + (last.summary || '').substring(0, 60) : null,
  completedTurns: turns.length,
  scrollGap: gap,
  atBottom: gap >= 0 && gap < 50,
  pendingQuestion: !!s.agentQuestions[sid],
  pendingPlanApproval: !!s.planApprovals[sid],
  pendingApproval: !!s.agentApprovals?.[sid],
  queuedMessages: (s.queuedMessages[sid] || []).length,
  planMode: s.planMode[sid] || false,
  fastMode: s.fastMode[sid] || false,
  thinkingEnabled: s.thinkingEnabled[sid] || false,
  showThinking: s.showThinkingBlocks[sid] === true,
  thinkingLength: thinking.length,
  effortLevel: s.effortLevel[sid] || 'auto',
  model: s.selectedModel[sid] ?? null,
};
JS
```

## `send "message"`

Replace `MESSAGE_TEXT_HERE` with the message, escaping backticks as `` \` ``.

The UI path (`markChatTurnStarting` in `src/ui/src/components/chat/chatTurnLifecycle.ts`) updates the store before invoking the command. This action mirrors those store updates so that `wait`, `monitor` and `status` see the turn start. It doesn't add the optimistic user message the UI inserts (`addPersistedUserMessageToStore`), so the user bubble may only appear once history reloads. Null toolbar fields fall back to the backend defaults, not to the toolbar state. Pass `s.planMode[sid]` and the other toolbar values if you need them.

```bash
${CLAUDE_SKILL_DIR}/scripts/debug-eval.sh <<'JS'
const s = window.__CLAUDETTE_STORE__.getState();
const wsId = s.selectedWorkspaceId;
const sid = wsId ? (s.selectedSessionIdByWorkspaceId?.[wsId] ?? s.sessionsByWorkspace?.[wsId]?.[0]?.id) : null;
const session = wsId ? (s.sessionsByWorkspace?.[wsId] || []).find(x => x.id === sid) : null;
const ws = s.workspaces.find(w => w.id === wsId);
if (!wsId) return 'ERROR: no workspace selected';
if (!sid) return 'ERROR: no chat session for workspace';
if (session?.agent_status === 'Running') return 'ERROR: agent already running in this session';
// Mirror markChatTurnStarting().
s.setQueuedMessageAutoDispatchPaused(sid, false);
s.clearAgentQuestion(sid);
s.clearPlanApproval(sid);
s.clearAgentApproval(sid);
s.updateWorkspace(wsId, { agent_status: 'Running' });
s.setPromptStartTime(wsId, Date.now());
s.updateChatSession(sid, { agent_status: 'Running' });
s.clearUnreadCompletion(wsId);
try {
  await window.__CLAUDETTE_INVOKE__('send_chat_message', {
    sessionId: sid,
    messageId: null,
    content: `MESSAGE_TEXT_HERE`,
    mentionedFiles: null,
    permissionLevel: null,
    model: null,
    fastMode: null,
    thinkingEnabled: null,
    planMode: null,
    effort: null,
    chromeEnabled: null,
    disable1mContext: null,
    backendId: null,
    attachments: null,
  });
} catch (e) {
  s.updateChatSession(sid, { agent_status: 'Idle' });
  throw e;
}
return 'Sent to ' + ws?.name + ' / ' + (session?.name ?? sid);
JS
```

On failure this only resets the session status. The UI's `rollbackChatTurnStarting` also re-syncs the workspace status, so check `status` afterwards.

## `state`

```bash
${CLAUDE_SKILL_DIR}/scripts/debug-eval.sh <<'JS'
const s = window.__CLAUDETTE_STORE__.getState();
const wsId = s.selectedWorkspaceId;
const sid = wsId ? (s.selectedSessionIdByWorkspaceId?.[wsId] ?? s.sessionsByWorkspace?.[wsId]?.[0]?.id) : null;
const session = wsId ? (s.sessionsByWorkspace?.[wsId] || []).find(x => x.id === sid) : null;
const ws = s.workspaces.find(w => w.id === wsId);
const lines = [];
if (wsId && sid) {
  const msgs = s.chatMessages[sid] || [];
  const stream = s.streamingContent[sid] || '';
  const thinking = s.streamingThinking[sid] || '';
  const acts = s.toolActivities[sid] || [];
  const turns = s.completedTurns[sid] || [];
  const running = session?.agent_status === 'Running' || stream.length > 0 || acts.length > 0 || thinking.length > 0;
  lines.push('=== Active: ' + ws?.name + ' (' + wsId.substring(0, 8) + ') / session ' + (session?.name ?? '?') + ' (' + sid.substring(0, 8) + ') ===');
  lines.push('  agentStatus: ' + (running ? 'Running' : session?.agent_status) + ' (workspace: ' + JSON.stringify(ws?.agent_status) + ')');
  lines.push('  sessions in workspace: ' + (s.sessionsByWorkspace?.[wsId] || []).length);
  lines.push('  messages: ' + msgs.length + (msgs.length > 0 ? ' (last: ' + msgs[msgs.length - 1].role + ')' : ''));
  lines.push('  streaming: ' + (stream.length > 0 ? stream.length + ' chars' : 'false'));
  lines.push('  activeTools: ' + acts.length + (acts.length > 0 ? ' (last: ' + acts[acts.length - 1].toolName + ')' : ''));
  lines.push('  completedTurns: ' + turns.length);
  lines.push('  planMode: ' + (s.planMode[sid] || false));
  lines.push('  thinkingEnabled: ' + (s.thinkingEnabled[sid] || false));
  lines.push('  showThinking: ' + (s.showThinkingBlocks[sid] === true));
  lines.push('  thinkingLength: ' + thinking.length);
  lines.push('  effortLevel: ' + (s.effortLevel[sid] || 'auto'));
} else {
  lines.push(wsId ? '=== ' + ws?.name + ': no chat session ===' : '=== No workspace selected ===');
}
const others = s.workspaces.filter(w => w.id !== wsId);
if (others.length > 0) {
  lines.push('', '=== Other Workspaces ===');
  others.forEach(w => {
    const sessions = s.sessionsByWorkspace?.[w.id] || [];
    const mc = sessions.reduce((n, x) => n + (s.chatMessages[x.id] || []).length, 0);
    lines.push('  ' + w.name + ': ' + JSON.stringify(w.agent_status) + ', ' + sessions.length + ' sessions, ' + mc + ' loaded msgs');
  });
}
lines.push('', '=== Global ===');
lines.push('  repositories: ' + s.repositories.length);
lines.push('  sidebar: ' + s.sidebarVisible + ', rightSidebar: ' + s.rightSidebarVisible);
lines.push('  terminal: ' + s.terminalPanelVisible);
lines.push('  diffFiles: ' + s.diffFiles.length);
lines.push('  theme: ' + s.currentThemeId);
return lines.join('\n');
JS
```

Sessions only have messages in the store once they've been loaded, so "loaded msgs" can be 0 for workspaces you haven't opened.

## `state <key>`

```bash
${CLAUDE_SKILL_DIR}/scripts/debug-eval.sh 'return window.__CLAUDETTE_STORE__.getState().KEY_NAME'
```

For session-keyed maps, index by `sid` (resolveSession preamble), not by workspace id.

## `watch <key>` / `unwatch`

```bash
${CLAUDE_SKILL_DIR}/scripts/debug-eval.sh <<'JS'
window.__CLAUDETTE_DEBUG_UNSUB__?.();
window.__CLAUDETTE_DEBUG_UNSUB__ = window.__CLAUDETTE_STORE__.subscribe((state, prev) => {
  if (state.KEY_NAME !== prev.KEY_NAME) {
    console.log('[debug] KEY_NAME changed:', { prev: prev.KEY_NAME, next: state.KEY_NAME });
  }
});
return 'Watching KEY_NAME (check webview console)';
JS
```

```bash
${CLAUDE_SKILL_DIR}/scripts/debug-eval.sh <<'JS'
window.__CLAUDETTE_DEBUG_UNSUB__?.();
delete window.__CLAUDETTE_DEBUG_UNSUB__;
return 'All watchers removed';
JS
```

## `trace <action>` / `untrace`

```bash
${CLAUDE_SKILL_DIR}/scripts/debug-eval.sh <<'JS'
const store = window.__CLAUDETTE_STORE__;
const orig = store.getState().ACTION_NAME;
if (typeof orig !== 'function') return 'ERROR: ACTION_NAME is not a function';
store.setState({
  ACTION_NAME: (...args) => {
    console.log('[debug] ACTION_NAME called:', args);
    return orig(...args);
  }
});
window.__CLAUDETTE_DEBUG_TRACED__ = window.__CLAUDETTE_DEBUG_TRACED__ || [];
window.__CLAUDETTE_DEBUG_TRACED__.push({ name: 'ACTION_NAME', orig });
return 'Tracing ACTION_NAME (check webview console)';
JS
```

```bash
${CLAUDE_SKILL_DIR}/scripts/debug-eval.sh <<'JS'
(window.__CLAUDETTE_DEBUG_TRACED__ || []).forEach(({ name, orig }) => {
  window.__CLAUDETTE_STORE__.setState({ [name]: orig });
});
window.__CLAUDETTE_DEBUG_TRACED__ = [];
return 'All traces removed';
JS
```

Tracing only catches calls made through `getState().ACTION_NAME` after the patch. Code that captured the function earlier keeps calling the original.

## `hotkeys on` / `hotkeys off`

Overrides `setMetaKeyHeld` to ignore `false`, so the badges stay on through Cmd+Tab, blur and keypresses.

```bash
${CLAUDE_SKILL_DIR}/scripts/debug-eval.sh <<'JS'
const store = window.__CLAUDETTE_STORE__;
const orig = store.getState().setMetaKeyHeld;
window.__META_ORIG__ = orig;
store.setState({ setMetaKeyHeld: (held) => { if (held) orig(held); } });
orig(true);
return 'Hotkey badges LOCKED on';
JS
```

```bash
${CLAUDE_SKILL_DIR}/scripts/debug-eval.sh <<'JS'
const store = window.__CLAUDETTE_STORE__;
if (window.__META_ORIG__) {
  store.setState({ setMetaKeyHeld: window.__META_ORIG__ });
  window.__META_ORIG__(false);
  delete window.__META_ORIG__;
}
return 'Hotkey badges unlocked';
JS
```

## `snapshot`

```bash
${CLAUDE_SKILL_DIR}/scripts/debug-eval.sh <<'JS'
const state = window.__CLAUDETTE_STORE__.getState();
return Object.fromEntries(Object.entries(state).filter(([, v]) => typeof v !== 'function'));
JS
```

The output can be large. Prefer `state <key>` when you know what you need.
