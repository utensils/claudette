import { describe, expect, it } from "vitest";
import "../../i18n";
import type {
  AppChatMessage,
  AppChatPendingQuestion,
  AppChatToolCall,
} from "../../services/tauri/appChat";
import { toolCallReadLines, toolCallRowStatus } from "../chat/toolCallRowMeta";
import {
  APP_CHAT_SESSION_ID,
  toAgentQuestion,
  toChatMessage,
  toCompletedTurn,
  toToolActivity,
} from "./appChatAdapter";

describe("appChatAdapter", () => {
  it("maps AppChatToolCall into ToolActivity with summary, live status, and read line count", () => {
    const running: AppChatToolCall = {
      tool_use_id: "tu-run",
      name: "Grep",
      input: { pattern: "foo", path: "src/" },
      output: null,
      is_error: false,
      status: "running",
    };
    const runningAct = toToolActivity(running);
    expect(runningAct.toolUseId).toBe("tu-run");
    expect(runningAct.toolName).toBe("Grep");
    expect(runningAct.summary).toBe("foo in src/");
    expect(toolCallRowStatus(runningAct, true)).toBe("running");

    const doneEmpty: AppChatToolCall = {
      tool_use_id: "tu-empty",
      name: "mcp__claudette__claudette_update_setting",
      input: { key: "theme_mode", value: "light" },
      output: null,
      is_error: false,
      status: "done",
    };
    const doneEmptyAct = toToolActivity(doneEmpty);
    expect(doneEmptyAct.summary).toBe("theme_mode");
    expect(toolCallRowStatus(doneEmptyAct, true)).toBe("done");
    expect(toolCallReadLines(doneEmptyAct)).toBeNull();

    const doneRead: AppChatToolCall = {
      tool_use_id: "tu-read",
      name: "Read",
      input: { file_path: "/repo/src/main.rs" },
      output: "     1→fn main() {}\n     2→// end",
      is_error: false,
      status: "done",
    };
    const doneReadAct = toToolActivity(doneRead);
    expect(doneReadAct.summary).toBe("/repo/src/main.rs");
    expect(toolCallReadLines(doneReadAct)).toBe(2);
  });

  it("maps AppChatMessage roles and completed turns cleanly", () => {
    const msg: AppChatMessage = {
      id: "m-1",
      role: "assistant",
      content: "Done.",
      thinking: "Thought",
      tool_calls: [
        {
          tool_use_id: "tu-1",
          name: "Read",
          input: { file_path: "Cargo.toml" },
          output: "1→[package]",
          is_error: false,
          status: "done",
        },
      ],
      created_at: "2026-12-30T00:00:00Z",
    };

    const chatMsg = toChatMessage(msg);
    expect(chatMsg.role).toBe("Assistant");
    expect(chatMsg.workspace_id).toBe(APP_CHAT_SESSION_ID);
    expect(chatMsg.chat_session_id).toBe(APP_CHAT_SESSION_ID);
    expect(chatMsg.thinking).toBe("Thought");

    expect(toChatMessage({ ...msg, role: "user" }).role).toBe("User");
    expect(toChatMessage({ ...msg, role: "system" }).role).toBe("System");

    const turn = toCompletedTurn(msg, 1);
    expect(turn.id).toBe("m-1");
    expect(turn.afterMessageIndex).toBe(1);
    expect(turn.collapsed).toBe(true);
    expect(turn.activities).toHaveLength(1);
    expect(turn.activities[0].toolUseId).toBe("tu-1");
  });

  it("only preserves optionId and kind when acp_method is present", () => {
    const acpPending: AppChatPendingQuestion = {
      tool_use_id: "tu-acp",
      acp_method: "session/request_permission",
      questions: [
        {
          question: "Allow?",
          options: [
            { label: "Allow", optionId: "once", kind: "allow_once" },
            { label: "Allow", optionId: "always", kind: "allow_always" },
          ],
        },
      ],
    };
    const acpAdapted = toAgentQuestion(acpPending);
    expect(acpAdapted.questions[0].options[1]).toEqual({
      label: "Allow",
      optionId: "always",
      kind: "allow_always",
    });

    const nonAcpPending: AppChatPendingQuestion = {
      tool_use_id: "tu-plain",
      questions: [
        {
          question: "Allow?",
          options: [
            {
              label: "Yes",
              description: "Proceed",
              optionId: "always",
              kind: "allow_always",
            },
          ],
        },
      ],
    };
    const nonAcpAdapted = toAgentQuestion(nonAcpPending);
    expect(nonAcpAdapted.questions[0].options[0]).toEqual({
      label: "Yes",
      description: "Proceed",
    });
  });
});
