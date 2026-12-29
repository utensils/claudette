import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn(() => Promise.resolve({})));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import {
  getAnalyticsMetrics,
  getDashboardMetrics,
  getMetricDetail,
  getSessionCost,
  getWorkspaceUsageTotals,
} from "./metrics";

beforeEach(() => invoke.mockClear());

describe("metrics wrappers", () => {
  it("omit range when not given, so the payload matches today's Rust", async () => {
    await getDashboardMetrics();
    await getAnalyticsMetrics();
    expect(invoke).toHaveBeenNthCalledWith(1, "get_dashboard_metrics");
    expect(invoke).toHaveBeenNthCalledWith(2, "get_analytics_metrics");
    expect(invoke.mock.calls.every((c) => (c as unknown[]).length === 1)).toBe(true);
  });

  it("pass { range } when given", async () => {
    await getDashboardMetrics("7d");
    await getAnalyticsMetrics("today");
    expect(invoke).toHaveBeenNthCalledWith(1, "get_dashboard_metrics", { range: "7d" });
    expect(invoke).toHaveBeenNthCalledWith(2, "get_analytics_metrics", { range: "today" });
  });

  it("invoke get_workspace_usage_totals with camelCase workspaceIds", async () => {
    await getWorkspaceUsageTotals(["a", "b"]);
    await getWorkspaceUsageTotals(["a"], "30d");
    expect(invoke).toHaveBeenNthCalledWith(1, "get_workspace_usage_totals", { workspaceIds: ["a", "b"] });
    expect(invoke).toHaveBeenNthCalledWith(2, "get_workspace_usage_totals", {
      workspaceIds: ["a"],
      range: "30d",
    });
  });

  it("invoke get_metric_detail with camelCase splitBy, omitting unset args", async () => {
    await getMetricDetail("sessions");
    await getMetricDetail("success", "7d", "repository");
    expect(invoke).toHaveBeenNthCalledWith(1, "get_metric_detail", { metric: "sessions" });
    expect(invoke).toHaveBeenNthCalledWith(2, "get_metric_detail", {
      metric: "success",
      range: "7d",
      splitBy: "repository",
    });
  });

  it("invoke get_session_cost with camelCase chatSessionId", async () => {
    await getSessionCost("sess-1");
    expect(invoke).toHaveBeenCalledWith("get_session_cost", { chatSessionId: "sess-1" });
  });
});
