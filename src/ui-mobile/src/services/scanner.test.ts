import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { isScannerAvailable, scanQr, setScannerLoader, type ScannerLoader } from "./scanner";

type Mod = Awaited<ReturnType<ScannerLoader>>;

function plugin(over: Partial<Mod> = {}): Mod {
  return {
    scan: vi.fn(async () => ({ content: "claudette://host:7683/abc" })),
    cancel: vi.fn(async () => undefined),
    checkPermissions: vi.fn(async () => "granted" as const),
    requestPermissions: vi.fn(async () => "granted" as const),
    openAppSettings: vi.fn(async () => undefined),
    Format: { QRCode: "QR_CODE" },
    ...over,
  };
}

afterEach(() => setScannerLoader(null));

describe("isScannerAvailable", () => {
  it("is true when the plugin loads and its native half answers", async () => {
    setScannerLoader(async () => plugin());
    expect(await isScannerAvailable()).toBe(true);
  });

  it("is false when the plugin cannot be loaded", async () => {
    setScannerLoader(async () => {
      throw new Error("Failed to resolve module specifier");
    });
    expect(await isScannerAvailable()).toBe(false);
  });

  it("is false on the desktop build, where the native half rejects", async () => {
    setScannerLoader(async () =>
      plugin({
        checkPermissions: vi.fn(async () => {
          throw new Error("plugin barcode-scanner not found");
        }),
      }),
    );
    expect(await isScannerAvailable()).toBe(false);
  });
});

describe("scanQr", () => {
  it("asks for the camera when it has not been asked, then scans for QR only", async () => {
    const mod = plugin({ checkPermissions: vi.fn(async () => "prompt" as const) });
    setScannerLoader(async () => mod);
    expect(await scanQr()).toEqual({ ok: true, content: "claudette://host:7683/abc" });
    expect(mod.requestPermissions).toHaveBeenCalledTimes(1);
    expect(mod.scan).toHaveBeenCalledWith({ formats: ["QR_CODE"] });
  });

  it("reports a refused camera without scanning", async () => {
    const mod = plugin({
      checkPermissions: vi.fn(async () => "prompt" as const),
      requestPermissions: vi.fn(async () => "denied" as const),
    });
    setScannerLoader(async () => mod);
    expect(await scanQr()).toEqual({ ok: false, reason: "denied" });
    expect(mod.scan).not.toHaveBeenCalled();
  });

  it("tells a missing plugin from a failed scan", async () => {
    setScannerLoader(async () => {
      throw new Error("nope");
    });
    expect(await scanQr()).toEqual({ ok: false, reason: "unavailable" });
    setScannerLoader(async () =>
      plugin({
        scan: vi.fn(async () => {
          throw new Error("camera busy");
        }),
      }),
    );
    expect(await scanQr()).toEqual({ ok: false, reason: "failed" });
  });
});

describe("the bundle", () => {
  // Vite leaves a bare specifier in the output when the import carries
  // `@vite-ignore`, and the webview cannot resolve it (the bug that made the
  // scanner always unavailable on a phone).
  it("does not mark the plugin import as ignored by Vite", () => {
    const source = readFileSync(join(__dirname, "scanner.ts"), "utf8");
    const code = source.split("\n").filter((l) => !/^\s*(\/\/|\*|\/\*)/.test(l)).join("\n");
    expect(code).not.toContain("@vite-ignore");
    expect(code).toContain('import("@tauri-apps/plugin-barcode-scanner")');
  });
});
