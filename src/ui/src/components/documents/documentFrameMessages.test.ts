import { describe, expect, it } from "vitest";
import {
  DOCUMENT_FRAME_SANDBOX,
  MAX_FRAME_HEIGHT,
  MAX_QUOTE_LENGTH,
  MAX_URL_LENGTH,
  createRateLimiter,
  documentFrameSrc,
  choiceActivation,
  hasUserActivation,
  isOpenLinkAttempt,
  parseDocumentFrameMessage,
  splitUrlForDisplay,
  toOpenableUrl,
} from "./documentFrameMessages";

const ID = "0b8f5c1e-3a2d-4c6b-9e7f-1a2b3c4d5e6f";
const mounted = { documentId: ID, version: 3 };
const frameWindow = { name: "frame" };

function msg(fields: Record<string, unknown>, source: unknown = frameWindow) {
  return {
    source,
    data: { claudetteDoc: 1, documentId: ID, version: 3, ...fields },
  };
}

describe("DOCUMENT_FRAME_SANDBOX", () => {
  it("is exactly scripts and popups", () => {
    expect(DOCUMENT_FRAME_SANDBOX).toBe("allow-scripts allow-popups");
  });
});

describe("documentFrameSrc", () => {
  it("uses the custom scheme on macOS and Linux and the localhost form on Windows", () => {
    expect(documentFrameSrc(ID, 3, "mac")).toBe(`claudette-doc://${ID}/v3`);
    expect(documentFrameSrc(ID, 3, "linux")).toBe(`claudette-doc://${ID}/v3`);
    expect(documentFrameSrc(ID, 3, "windows")).toBe(`http://claudette-doc.localhost/${ID}/v3`);
  });

  it("puts a received document under its own namespace on every platform", () => {
    expect(documentFrameSrc(ID, 3, "mac", "received")).toBe(`claudette-doc://received/${ID}/v3`);
    expect(documentFrameSrc(ID, 3, "linux", "received")).toBe(`claudette-doc://received/${ID}/v3`);
    expect(documentFrameSrc(ID, 3, "windows", "received")).toBe(
      `http://claudette-doc.localhost/received/${ID}/v3`,
    );
    expect(documentFrameSrc("../x", 1, "mac", "received")).toBe("claudette-doc://received/..%2Fx/v1");
  });

  it("cannot be steered by a hostile id", () => {
    expect(documentFrameSrc("../x?y#z", 1, "mac")).toBe("claudette-doc://..%2Fx%3Fy%23z/v1");
  });
});

describe("parseDocumentFrameMessage", () => {
  it("accepts the three kinds from the mounted frame", () => {
    expect(parseDocumentFrameMessage(msg({ kind: "height", height: 640.2 }), frameWindow, mounted)).toEqual({
      kind: "height",
      height: 641,
    });
    expect(parseDocumentFrameMessage(msg({ kind: "selection", quote: "hello" }), frameWindow, mounted)).toEqual({
      kind: "selection",
      quote: "hello",
      documentId: ID,
      version: 3,
    });
    expect(
      parseDocumentFrameMessage(msg({ kind: "open-link", url: "https://example.com/a?b=1" }), frameWindow, mounted),
    ).toEqual({ kind: "open-link", url: "https://example.com/a?b=1" });
  });

  it("ignores a message from any other window", () => {
    const message = msg({ kind: "height", height: 100 }, { name: "other" });
    expect(parseDocumentFrameMessage(message, frameWindow, mounted)).toBeNull();
    expect(parseDocumentFrameMessage(msg({ kind: "height", height: 100 }, null), null, mounted)).toBeNull();
    expect(parseDocumentFrameMessage(msg({ kind: "height", height: 100 }, globalThis), frameWindow, mounted)).toBeNull();
  });

  it("ignores unknown kinds and malformed envelopes", () => {
    for (const data of [
      { claudetteDoc: 1, documentId: ID, version: 3, kind: "html", html: "<p>" },
      { claudetteDoc: 1, documentId: ID, version: 3, kind: "invoke", cmd: "open_url" },
      { claudetteDoc: 1, documentId: ID, version: 3 },
      { documentId: ID, version: 3, kind: "height", height: 1 },
      { claudetteDoc: "1", documentId: ID, version: 3, kind: "height", height: 1 },
      [1, 2],
      "height",
      null,
      undefined,
      Object.assign(Object.create({ kind: "height" }), { claudetteDoc: 1, documentId: ID, version: 3, height: 1 }),
    ]) {
      expect(parseDocumentFrameMessage({ source: frameWindow, data }, frameWindow, mounted)).toBeNull();
    }
  });

  it("ignores a mismatched version or document", () => {
    expect(parseDocumentFrameMessage(msg({ kind: "height", height: 1, version: 2 }), frameWindow, mounted)).toBeNull();
    expect(parseDocumentFrameMessage(msg({ kind: "height", height: 1, version: "3" }), frameWindow, mounted)).toBeNull();
    expect(
      parseDocumentFrameMessage(msg({ kind: "height", height: 1, documentId: "other" }), frameWindow, mounted),
    ).toBeNull();
  });

  it("ignores non-finite, negative, absurd or non-numeric heights", () => {
    for (const height of [NaN, Infinity, -Infinity, -1, MAX_FRAME_HEIGHT + 1, 1e308, "100", null, {}]) {
      expect(parseDocumentFrameMessage(msg({ kind: "height", height }), frameWindow, mounted)).toBeNull();
    }
    expect(parseDocumentFrameMessage(msg({ kind: "height", height: MAX_FRAME_HEIGHT }), frameWindow, mounted)).not.toBeNull();
  });

  it("ignores an oversized or non-string quote", () => {
    const long = "x".repeat(MAX_QUOTE_LENGTH + 1);
    expect(parseDocumentFrameMessage(msg({ kind: "selection", quote: long }), frameWindow, mounted)).toBeNull();
    expect(parseDocumentFrameMessage(msg({ kind: "selection", quote: 42 }), frameWindow, mounted)).toBeNull();
    const max = "x".repeat(MAX_QUOTE_LENGTH);
    expect(parseDocumentFrameMessage(msg({ kind: "selection", quote: max }), frameWindow, mounted)).not.toBeNull();
    expect(parseDocumentFrameMessage(msg({ kind: "selection", quote: "" }), frameWindow, mounted)).not.toBeNull();
  });

  it("ignores links that are not openable", () => {
    for (const url of [
      "javascript:alert(1)",
      "file:///etc/passwd",
      "tauri://localhost/index.html",
      `claudette-doc://${ID}/v1`,
      "mailto:a@example.com",
      "data:text/html,<p>",
      "blob:https://example.com/x",
      42,
    ]) {
      expect(parseDocumentFrameMessage(msg({ kind: "open-link", url }), frameWindow, mounted)).toBeNull();
    }
  });
});

describe("toOpenableUrl", () => {
  it("returns the normalised href of http and https links", () => {
    expect(toOpenableUrl("https://Example.com/a")).toBe("https://example.com/a");
    expect(toOpenableUrl("http://example.com")).toBe("http://example.com/");
    expect(toOpenableUrl("https://example.com/?a=1&b=2")).toBe("https://example.com/?a=1&b=2");
    expect(toOpenableUrl("https://example.com/a%20b")).toBe("https://example.com/a%20b");
  });

  it("refuses other schemes, credentials and unparseable input", () => {
    for (const url of [
      "javascript:alert(1)",
      "JAVASCRIPT:alert(1)",
      "file:///etc/passwd",
      "tauri://localhost/",
      "claudette-doc://x/v1",
      "ftp://example.com/",
      "https://user:pass@example.com/",
      "https://user@example.com/",
      "https://",
      "not a url",
      "//example.com/",
      "",
      null,
      undefined,
      {},
    ]) {
      expect(toOpenableUrl(url)).toBeNull();
    }
  });

  it("refuses characters outside the URL-safe set instead of re-encoding them", () => {
    for (const url of [
      "https://example.com/a|b",
      "https://example.com/?q=a|b",
      "https://example.com/a^b",
      "https://example.com/?q=a^b",
      "https://example.com/%zz",
      "https://example.com/%",
      'https://example.com/a"b',
      'https://example.com/?q="x"',
      "https://example.com/a\nb",
      "https://example.com/a\r\nb",
      "https://example.com/a\tb",
      "https://example.com/a b",
      "https://example.com/a\\b",
      "https://example.com/a`b",
      "https://example.com/ä",
    ]) {
      expect(toOpenableUrl(url)).toBeNull();
    }
  });

  it("never returns a character outside the RFC 3986 set", () => {
    const samples = ["https://example.com/a'b?q='&x=(1)", "https://example.com/[x]?a=b;c,d", "https://example.com/~a_b-c.d"];
    for (const url of samples) {
      const out = toOpenableUrl(url);
      expect(out).not.toBeNull();
      expect(out).toMatch(/^[A-Za-z0-9\-._~:/?#[\]@!$&'()*+,;=%]+$/);
    }
  });

  it("refuses overlong links", () => {
    const long = `https://example.com/${"a".repeat(MAX_URL_LENGTH)}`;
    expect(toOpenableUrl(long)).toBeNull();
  });
});

describe("createRateLimiter", () => {
  it("drops a flood beyond the limit and recovers after the window", () => {
    let t = 0;
    const limiter = createRateLimiter(60, 1000, () => t);
    let allowed = 0;
    for (let i = 0; i < 10_000; i++) if (limiter.allow()) allowed++;
    expect(allowed).toBe(60);
    t = 999;
    expect(limiter.allow()).toBe(false);
    t = 1000;
    expect(limiter.allow()).toBe(true);
  });
});

describe("choiceActivation", () => {
  it("is unsupported without the API, otherwise follows isActive", () => {
    expect(choiceActivation(undefined)).toBe("unsupported");
    expect(choiceActivation({} as Navigator)).toBe("unsupported");
    expect(choiceActivation({ userActivation: { isActive: true } } as unknown as Navigator)).toBe("active");
    expect(choiceActivation({ userActivation: { isActive: false } } as unknown as Navigator)).toBe("inactive");
    expect(choiceActivation({ userActivation: { isActive: "yes" } } as unknown as Navigator)).toBe("inactive");
  });
});

describe("hasUserActivation", () => {
  it("follows navigator.userActivation when present", () => {
    expect(hasUserActivation({ userActivation: { isActive: false } } as unknown as Navigator)).toBe(false);
    expect(hasUserActivation({ userActivation: { isActive: true } } as unknown as Navigator)).toBe(true);
  });

  it("fails closed when the API is missing or malformed", () => {
    expect(hasUserActivation({} as Navigator)).toBe(false);
    expect(hasUserActivation(undefined)).toBe(false);
    expect(hasUserActivation({ userActivation: { isActive: "yes" } } as unknown as Navigator)).toBe(false);
  });
});

describe("isOpenLinkAttempt", () => {
  it("counts any open-link post, valid or not", () => {
    expect(isOpenLinkAttempt({ kind: "open-link", url: "javascript:alert(1)" })).toBe(true);
    expect(isOpenLinkAttempt({ kind: "open-link" })).toBe(true);
    expect(isOpenLinkAttempt({ kind: "selection" })).toBe(false);
    expect(isOpenLinkAttempt("open-link")).toBe(false);
    expect(isOpenLinkAttempt(null)).toBe(false);
  });
});

describe("splitUrlForDisplay", () => {
  it("separates the host of a normalised URL", () => {
    expect(splitUrlForDisplay("https://example.com:8443/a?b#c")).toEqual({
      prefix: "https://",
      host: "example.com:8443",
      rest: "/a?b#c",
    });
    expect(splitUrlForDisplay("https://xn--exmple-cua.com/")).toEqual({
      prefix: "https://",
      host: "xn--exmple-cua.com",
      rest: "/",
    });
  });

  it("refuses anything that is not already normalised and openable", () => {
    expect(splitUrlForDisplay("https://EXAMPLE.com")).toBeNull();
    expect(splitUrlForDisplay("https://user@example.com/")).toBeNull();
    expect(splitUrlForDisplay("javascript:alert(1)")).toBeNull();
  });
});

describe("parseDocumentFrameMessage: choice", () => {
  const pick = { kind: "choice", optionId: "B", optionName: "Catch up on wake", caption: "Missed runs" };

  it("accepts a pick from the mounted frame and binds it to the mounted version", () => {
    expect(parseDocumentFrameMessage(msg(pick), frameWindow, mounted)).toEqual({
      ...pick,
      documentId: ID,
      version: 3,
    });
    // Exactly at the caps.
    const full = { ...pick, optionId: "x".repeat(16), optionName: "n".repeat(200), caption: "c".repeat(200) };
    expect(parseDocumentFrameMessage(msg(full), frameWindow, mounted)).not.toBeNull();
  });

  it("drops each malformed variant", () => {
    const bad: Array<Record<string, unknown>> = [
      { optionId: undefined },
      { optionId: 7 },
      { optionName: null },
      { caption: ["Missed runs"] },
      { optionId: "" },
      { optionName: "   " },
      { optionId: "x".repeat(17) },
      { optionName: "n".repeat(201) },
      { caption: "c".repeat(201) },
      { optionName: "line\nbreak" },
      { caption: "bell\u0007" },
      { optionId: "B\u0085" },
    ];
    for (const fields of bad) {
      expect(parseDocumentFrameMessage(msg({ ...pick, ...fields }), frameWindow, mounted), JSON.stringify(fields)).toBeNull();
    }
  });

  it("removes bidi controls from the name and caption, and drops a field left blank", () => {
    const rlo = { ...pick, optionName: "\u202eekaw no pu hctaC", caption: "\u2066Missed\u2069 runs\u202a\u202c" };
    expect(parseDocumentFrameMessage(msg(rlo), frameWindow, mounted)).toMatchObject({
      optionName: "ekaw no pu hctaC",
      caption: "Missed runs",
    });
    expect(parseDocumentFrameMessage(msg({ ...pick, optionName: "\u202d\u2067 " }), frameWindow, mounted)).toBeNull();
  });

  it("drops a forged id, version or source", () => {
    expect(parseDocumentFrameMessage(msg({ ...pick, documentId: "other" }), frameWindow, mounted)).toBeNull();
    expect(parseDocumentFrameMessage(msg({ ...pick, version: 2 }), frameWindow, mounted)).toBeNull();
    expect(parseDocumentFrameMessage(msg({ ...pick, version: "3" }), frameWindow, mounted)).toBeNull();
    expect(parseDocumentFrameMessage(msg(pick, { name: "other frame" }), frameWindow, mounted)).toBeNull();
    expect(parseDocumentFrameMessage(msg(pick, null), frameWindow, mounted)).toBeNull();
  });
});
