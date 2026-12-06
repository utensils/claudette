#!/usr/bin/env bash
# Long-running session monitor — polls the Claudette debug server and logs state changes.
# Usage: ./debug-monitor.sh [--expr 'JS'] [--interval N] [--max N] [--logfile PATH]
#
# Writes to stdout AND a log file. Only prints when state changes (dedup).
# Designed to run via `run_in_background: true` from Claude Code.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
EVAL_SCRIPT="${SCRIPT_DIR}/debug-eval.sh"

# Defaults
INTERVAL=1
MAX_ITER=3600  # 1 hour at 1s interval
LOGFILE="/tmp/claudette-debug/monitor.log"

# Default JS expression: comprehensive state for the selected workspace's
# active chat session. Chat state is keyed by chat session id, so resolve it
# first (the resolveSession preamble from SKILL.md).
# agentStatus is "Running" when the session/workspace says so OR streaming /
# tool / thinking signals are present — the store value can lag when messages
# are sent via the debug eval API (bypasses the ChatPanel React handler).
JS_EXPR='const s=window.__CLAUDETTE_STORE__.getState();const w=s.selectedWorkspaceId;const sid=w?(s.selectedSessionIdByWorkspaceId?.[w]??s.sessionsByWorkspace?.[w]?.[0]?.id):null;if(!sid)return JSON.stringify({error:w?"no chat session for workspace":"no workspace selected"});const session=(s.sessionsByWorkspace?.[w]||[]).find(x=>x.id===sid);const ws=s.workspaces.find(x=>x.id===w);const acts=s.toolActivities[sid]||[];const completedTurns=(s.completedTurns[sid]||[]).length;const storeStatus=session?.agent_status??ws?.agent_status??"unknown";const c=document.querySelector("[class*=messages_]");const scrollGap=c?Math.round(c.scrollHeight-c.scrollTop-c.clientHeight):-1;const messageCount=(s.chatMessages[sid]||[]).length;const last=acts[acts.length-1];const inputJsonValid=last?.inputJson?((()=>{try{JSON.parse(last.inputJson);return true}catch{return false}})()):null;const streaming=(s.streamingContent[sid]||"").length>0;const thinking=(s.streamingThinking[sid]||"").length;const thinkingEnabled=s.thinkingEnabled[sid]||false;const showThinking=s.showThinkingBlocks[sid]===true;const effortLevel=s.effortLevel[sid]||"auto";const effectiveStatus=(storeStatus==="Running"||ws?.agent_status==="Running"||streaming||acts.length>0||thinking>0)?"Running":storeStatus;return JSON.stringify({toolCount:acts.length,completedTurns,agentStatus:effectiveStatus,scrollGap,messageCount,lastToolSummary:last?.summary?.substring(0,60)||"",inputJsonValid,streaming,thinking,thinkingEnabled,showThinking,effortLevel})'

# Parse args
while [[ $# -gt 0 ]]; do
  case "$1" in
    --expr)    JS_EXPR="$2"; shift 2 ;;
    --interval) INTERVAL="$2"; shift 2 ;;
    --max)     MAX_ITER="$2"; shift 2 ;;
    --logfile) LOGFILE="$2"; shift 2 ;;
    *) echo "Unknown option: $1" >&2; exit 1 ;;
  esac
done

mkdir -p "$(dirname "$LOGFILE")"

echo "=== Monitor started $(date -Iseconds) ===" | tee -a "$LOGFILE"
echo "=== Polling every ${INTERVAL}s, max ${MAX_ITER} iterations ===" | tee -a "$LOGFILE"
echo "=== Log: ${LOGFILE} ===" | tee -a "$LOGFILE"

prev=""
for i in $(seq 1 "$MAX_ITER"); do
  result=$("$EVAL_SCRIPT" "$JS_EXPR" 2>/dev/null) || true
  if [[ -n "$result" && "$result" != "$prev" ]]; then
    line="[$(date +%H:%M:%S) #${i}] ${result}"
    echo "$line" | tee -a "$LOGFILE"
    prev="$result"
  fi
  sleep "$INTERVAL"
done

echo "=== Monitor ended $(date -Iseconds) ===" | tee -a "$LOGFILE"
