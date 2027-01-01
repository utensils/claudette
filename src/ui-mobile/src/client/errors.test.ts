import { describe, expect, it } from "vitest";
import { parseRoleRefusal, roleAllows } from "./access";
import { errorMessage, RpcFailure, toRpcError } from "./errors";

describe("toRpcError", () => {
  it("reads B1's offline object", () => {
    const raw = { kind: "offline", connection_id: "c1", message: "Not connected to the server; the request was not sent." };
    expect(toRpcError(raw)).toEqual({
      kind: "offline",
      connectionId: "c1",
      message: "Not connected to the server; the request was not sent.",
    });
  });

  it("classifies host strings", () => {
    expect(toRpcError("Unknown method: get_inbox")).toEqual({
      kind: "unknown_method",
      method: "get_inbox",
      message: "Unknown method: get_inbox",
    });
    expect(toRpcError("Forbidden: submit_plan_approval needs the Approver role; this device is a Viewer")).toEqual({
      kind: "forbidden",
      message: "Forbidden: submit_plan_approval needs the Approver role; this device is a Viewer",
      required: "approver",
      actual: "viewer",
    });
    // The hosts' "no longer pending" wordings (claudette::ops::inbox::is_no_longer_pending).
    for (const gone of [
      "No pending permission request for tool_use_id tu-1 (pending: [])",
      "No pending MCP interaction for tool_use_id tu-1",
      "Session not found",
      "Agent session is not active",
    ]) {
      expect(toRpcError(gone).kind).toBe("no_longer_pending");
    }
    expect(toRpcError("Pending tool for tu-1 is ExitPlanMode, not AskUserQuestion").kind).toBe("server");
    expect(toRpcError("Workspace not found")).toEqual({ kind: "server", message: "Workspace not found" });
  });

  it("passes a classified failure through", () => {
    const failure = new RpcFailure({ kind: "server", message: "boom" });
    expect(toRpcError(failure)).toBe(failure.error);
  });
});

describe("errorMessage", () => {
  // Old screens used String(e), which shows the offline object as [object Object].
  it("gives text for the offline object, strings and errors", () => {
    expect(errorMessage({ kind: "offline", connection_id: "c1", message: "Not connected" })).toBe("Not connected");
    expect(errorMessage("plain")).toBe("plain");
    expect(errorMessage(new Error("thrown"))).toBe("thrown");
    expect(errorMessage(42)).toBe("42");
  });
});

describe("the phone's own storage errors", () => {
  it("are shown in the app's words, whatever wraps them", () => {
    const wrapped = "write the keychain item: keychain error: the change could not be saved to the phone's storage";
    expect(errorMessage(wrapped)).toBe("The phone could not save this. Free some space, then try again.");
    expect(errorMessage("keychain error: the store's file could not be read")).toBe(
      "The phone could not read its saved sign-ins. Close Claudette and open it again.",
    );
    expect(errorMessage("Android's secure storage did not answer: Java exception was thrown")).toBe(
      "The phone's secure storage did not answer. Try again.",
    );
  });
});

describe("roles", () => {
  it("learns the role from either refusal text", () => {
    expect(parseRoleRefusal("Forbidden: stop_agent needs the Approver role; this device is a Collaborator")).toEqual({
      method: "stop_agent",
      required: "approver",
      actual: "collaborator",
    });
    expect(
      parseRoleRefusal(
        "Forbidden: this chat's agent is running without tool approval; prompting it needs the Approver role, and this device is a Viewer",
      )?.actual,
    ).toBe("viewer");
    expect(parseRoleRefusal("Forbidden: outside the shared workspaces")).toBeNull();
  });

  it("gates methods by role, and nothing while the role is unknown", () => {
    expect(roleAllows("viewer", "submit_plan_approval")).toBe(false);
    expect(roleAllows("approver", "submit_plan_approval")).toBe(true);
    expect(roleAllows("viewer", "load_diff_files")).toBe(true);
    expect(roleAllows(null, "restore_workspace")).toBe(true);
    expect(roleAllows("viewer", "a_method_from_the_future")).toBe(true);
  });
});
