import { describe, expect, it } from "vitest";
import { checkCdnHost, unavailableReasonKey } from "./documentsSettingsLogic";

describe("checkCdnHost", () => {
  it("accepts a bare lowercase host and trims whitespace", () => {
    expect(checkCdnHost("  cdn.example.com ", [])).toEqual({ ok: true, host: "cdn.example.com" });
    expect(checkCdnHost("a-b.c0.io", [])).toEqual({ ok: true, host: "a-b.c0.io" });
  });

  it.each([
    "https://cdn.example.com",
    "cdn.example.com:8080",
    "cdn.example.com/lib",
    "CDN.example.com",
    "localhost",
    "example.c",
    "exa mple.com",
    "*.example.com",
    "example.com.",
  ])("rejects %s", (input) => {
    expect(checkCdnHost(input, [])).toEqual({ ok: false, error: "invalid" });
  });

  it("rejects empty and duplicate input", () => {
    expect(checkCdnHost("   ", [])).toEqual({ ok: false, error: "empty" });
    expect(checkCdnHost("unpkg.com", ["unpkg.com"])).toEqual({ ok: false, error: "duplicate" });
  });
});

describe("unavailableReasonKey", () => {
  it("maps each reason to its own string", () => {
    expect(unavailableReasonKey("platform")).toBe("documents_unavailable_platform");
    expect(unavailableReasonKey("webview_hardening")).toBe("documents_unavailable_webview");
    expect(unavailableReasonKey(null)).toBe("documents_unavailable_platform");
  });
});
