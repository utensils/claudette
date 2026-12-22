// The private-link reader (relay/PROTOCOL.md 22.4), served as /_/reader.js.
//
// 1. Parse the fragment strictly (22.1). If it is malformed, say the link is
//    incomplete and fetch nothing.
// 2. Fetch /l/<page_id>/blob from this origin, without credentials or a
//    referrer. Show a 404 or 410 as such.
// 3. Check the version byte, then decrypt with WebCrypto AES-GCM (iv = the
//    nonce, additionalData = the 46-byte AAD, tagLength 128). A failure says
//    the link is damaged or changed and renders nothing.
// 4. Decode the plaintext as UTF-8, fatally; the decoder drops a leading
//    byte order mark.
// 5. Load the sandbox shell /l/<page_id>/frame in a sandboxed iframe and,
//    once it has loaded, post it exactly one message
//    {type: "claudette-page", html} with target origin "*" (its origin is
//    opaque).
//
// The key lives only in this script's memory. It is never written to a URL,
// storage, a cookie, a message or a log, and nothing is sent to any host but
// this one. The fetch carries no fragment: fetch never sends one.
//
// Node loads this file in tests (relay/test/js/reader_test.js) through
// module.exports; in a browser `module` is undefined and the page runs.
(function () {
  "use strict";

  var ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
  var B64URL = /^[A-Za-z0-9_-]*$/;
  var PATH = /^\/l\/([A-Za-z0-9_-]{22})\/?$/;
  var LINK_PREFIX = "claudette-relay\u0000page-link\u0000v1\u0000";

  function encodeB64url(bytes) {
    var out = "";
    var acc = 0;
    var bits = 0;
    for (var i = 0; i < bytes.length; i++) {
      acc = (acc << 8) | bytes[i];
      bits += 8;
      while (bits >= 6) {
        bits -= 6;
        out += ALPHABET.charAt((acc >> bits) & 63);
      }
      acc &= (1 << bits) - 1;
    }
    if (bits > 0) out += ALPHABET.charAt((acc << (6 - bits)) & 63);
    return out;
  }

  // Strict base64url without padding (2.1): only the alphabet, no padding,
  // canonical trailing bits, and exactly `len` bytes when given.
  function decodeB64url(text, len) {
    if (typeof text !== "string" || !B64URL.test(text) || text.length % 4 === 1) return null;
    var out = [];
    var acc = 0;
    var bits = 0;
    for (var i = 0; i < text.length; i++) {
      acc = (acc << 6) | ALPHABET.indexOf(text.charAt(i));
      bits += 6;
      if (bits >= 8) {
        bits -= 8;
        out.push((acc >> bits) & 255);
      }
      acc &= (1 << bits) - 1;
    }
    if (acc !== 0) return null;
    var bytes = new Uint8Array(out);
    if (len !== undefined && bytes.length !== len) return null;
    if (encodeB64url(bytes) !== text) return null;
    return bytes;
  }

  // 22.1: exactly `v` and `k`, each once, in any order. Returns
  // {version: 1, key: Uint8Array(32)} or null for a malformed fragment.
  function parseFragment(fragment) {
    if (typeof fragment !== "string") return null;
    if (fragment.charAt(0) === "#") fragment = fragment.slice(1);
    var seen = {};
    var pairs = fragment.split("&");
    for (var i = 0; i < pairs.length; i++) {
      var eq = pairs[i].indexOf("=");
      if (eq < 0) return null;
      var name = pairs[i].slice(0, eq);
      if (name !== "v" && name !== "k") return null;
      if (Object.prototype.hasOwnProperty.call(seen, name)) return null;
      seen[name] = pairs[i].slice(eq + 1);
    }
    if (seen.v !== "1") return null;
    if (!Object.prototype.hasOwnProperty.call(seen, "k")) return null;
    var key = decodeB64url(seen.k, 32);
    if (!key) return null;
    return { version: 1, key: key };
  }

  // The 16-byte page id from a reader path (/l/<page_id>), or null.
  function pageIdFromPath(pathname) {
    var match = PATH.exec(pathname);
    if (!match) return null;
    var id = decodeB64url(match[1], 16);
    return id ? { text: match[1], bytes: id } : null;
  }

  // 22.4: prefix("page-link") || version || page_id, 46 bytes.
  function linkAad(version, pageId) {
    var aad = new Uint8Array(LINK_PREFIX.length + 1 + pageId.length);
    for (var i = 0; i < LINK_PREFIX.length; i++) aad[i] = LINK_PREFIX.charCodeAt(i);
    aad[LINK_PREFIX.length] = version;
    aad.set(pageId, LINK_PREFIX.length + 1);
    return aad;
  }

  // Opens a link blob. Resolves to the HTML, or rejects (wrong version,
  // wrong key, changed blob, invalid UTF-8).
  function decryptBlob(subtle, keyBytes, pageId, blob) {
    if (!(blob instanceof Uint8Array) || blob.length < 29 || blob[0] !== 1) {
      return Promise.reject(new Error("unsupported blob"));
    }
    var nonce = blob.subarray(1, 13);
    var ciphertext = blob.subarray(13);
    return subtle
      .importKey("raw", keyBytes, { name: "AES-GCM" }, false, ["decrypt"])
      .then(function (key) {
        return subtle.decrypt(
          { name: "AES-GCM", iv: nonce, additionalData: linkAad(1, pageId), tagLength: 128 },
          key,
          ciphertext
        );
      })
      .then(function (plain) {
        return new TextDecoder("utf-8", { fatal: true }).decode(plain);
      });
  }

  function Shown(message) {
    this.message = message;
  }

  function main() {
    var status = document.getElementById("status");
    var report = document.getElementById("report");

    function show(message) {
      status.textContent = message;
      status.hidden = false;
    }

    var page = pageIdFromPath(window.location.pathname);
    if (!page) {
      show("This link is incomplete.");
      return;
    }
    var base = "/l/" + page.text;
    report.setAttribute("href", base + "/report");
    report.hidden = false;

    var link = parseFragment(window.location.hash);
    if (!link) {
      show("This link is incomplete. Ask for the whole link, including everything after the #.");
      return;
    }

    window
      .fetch(base + "/blob", {
        method: "GET",
        mode: "same-origin",
        credentials: "omit",
        referrerPolicy: "no-referrer",
        cache: "no-store",
        redirect: "error"
      })
      .then(
        function (res) {
          if (res.status === 404) throw new Shown("There is no page here. It may have expired or been unpublished.");
          if (res.status === 410) throw new Shown("The operator of this relay removed this page.");
          if (!res.ok) throw new Shown("The page could not be loaded. Try again later.");
          return res.arrayBuffer();
        },
        function () {
          throw new Shown("The page could not be loaded. Try again later.");
        }
      )
      .then(function (buffer) {
        return decryptBlob(window.crypto.subtle, link.key, page.bytes, new Uint8Array(buffer)).catch(
          function () {
            throw new Shown("This link is damaged, or the page was changed. Nothing was shown.");
          }
        );
      })
      .then(
        function (html) {
          link.key.fill(0);
          render(base, html);
          status.hidden = true;
        },
        function (err) {
          link.key.fill(0);
          show(err instanceof Shown ? err.message : "The page could not be opened.");
        }
      );
  }

  function render(base, html) {
    var frame = document.createElement("iframe");
    frame.setAttribute("sandbox", "allow-scripts allow-popups");
    frame.setAttribute("referrerpolicy", "no-referrer");
    frame.setAttribute("title", "Private page");
    frame.className = "doc";
    var sent = false;
    frame.addEventListener("load", function () {
      if (sent) return;
      sent = true;
      frame.contentWindow.postMessage({ type: "claudette-page", html: html }, "*");
    });
    frame.setAttribute("src", base + "/frame");
    document.getElementById("doc").appendChild(frame);
  }

  var api = {
    encodeB64url: encodeB64url,
    decodeB64url: decodeB64url,
    parseFragment: parseFragment,
    pageIdFromPath: pageIdFromPath,
    linkAad: linkAad,
    decryptBlob: decryptBlob
  };

  if (typeof module === "object" && module && module.exports) {
    module.exports = api;
  } else if (typeof document !== "undefined") {
    main();
  }
})();
