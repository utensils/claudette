import { describe, expect, it } from "vitest";
import { ACP_PRESETS, buildCustomAcpBackend, parseAcpArgs } from "./AcpBackendAddForm";

describe("AcpBackendAddForm helpers", () => {
  it("parses whitespace-separated CLI arguments", () => {
    expect(parseAcpArgs("  --experimental-acp   --sandbox ")).toEqual([
      "--experimental-acp",
      "--sandbox",
    ]);
    expect(parseAcpArgs("")).toEqual([]);
  });

  it("builds a custom_acp backend with a deduplicated slug id", () => {
    const first = buildCustomAcpBackend({
      label: "Gemini CLI",
      command: "gemini",
      args: ["--experimental-acp"],
      existingIds: ["anthropic", "antigravity"],
    });
    expect(first.id).toBe("acp-gemini-cli");
    expect(first.kind).toBe("custom_acp");
    expect(first.command).toBe("gemini");
    expect(first.args).toEqual(["--experimental-acp"]);
    expect(first.model_discovery).toBe(true);

    const second = buildCustomAcpBackend({
      label: "Gemini CLI",
      command: "/opt/bin/gemini",
      args: ["--experimental-acp"],
      existingIds: ["acp-gemini-cli"],
    });
    expect(second.id).toBe("acp-gemini-cli-2");
  });

  it("exposes well-known ACP CLI presets", () => {
    expect(ACP_PRESETS.map((p) => p.command)).toEqual(["gemini", "goose", "opencode"]);
  });
});
