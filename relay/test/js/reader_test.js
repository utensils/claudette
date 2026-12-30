// Checks the private-link reader (priv/content/reader.js) against the
// section 19 private-link vector of relay/PROTOCOL.md. Run by
// test/claudette_relay_web/reader_js_test.exs with Node (or Bun):
//
//   node test/js/reader_test.js priv/content/reader.js
//
// The key below is the published test key of the vector, not a secret.
"use strict";

const path = require("path");
const reader = require(path.resolve(process.argv[2]));

const hex = (s) => Uint8Array.from(Buffer.from(s.replace(/\s+/g, ""), "hex"));
const text = (bytes) => Buffer.from(bytes).toString("hex");

const BLOB = hex(`
01777777777777777777777777e12bef0484f3ce459dc6adb9f233a63e610a07
7d063c72f32ac6d4095176c74f5491bd78af61557505858e893fb2ef5a903a1f
e5a5ee5a81cb4d0d66b142325c13f1ccd629e1a221f400f647e502e345c55de2
6f1f54b5de2a8ddfe1c4fe804681ce4ee6b8fba4e1fcb756646800
`);
const HTML =
  "<!DOCTYPE html><html><head><title>Weekly report</title></head><body><p>Hello</p></body></html>";
const PATH = "/l/RERERERERERERERERERERA";
const KEY_TEXT = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";
const FRAGMENT = "#v=1&k=" + KEY_TEXT;
const subtle = globalThis.crypto.subtle;

let failures = 0;
let passed = 0;

function check(cond, name) {
  if (cond) {
    passed++;
  } else {
    failures++;
    console.error("FAIL: " + name);
  }
}

async function rejects(promise, name) {
  try {
    await promise;
    check(false, name);
  } catch (_e) {
    check(true, name);
  }
}

async function seal(html, key, pageId, bom) {
  const nonce = new Uint8Array(12).fill(0x55);
  const body = new TextEncoder().encode(html);
  const plain = bom ? Uint8Array.from([0xef, 0xbb, 0xbf, ...body]) : body;
  const k = await subtle.importKey("raw", key, { name: "AES-GCM" }, false, ["encrypt"]);
  const ct = new Uint8Array(
    await subtle.encrypt(
      { name: "AES-GCM", iv: nonce, additionalData: reader.linkAad(1, pageId), tagLength: 128 },
      k,
      plain
    )
  );
  return Uint8Array.from([1, ...nonce, ...ct]);
}

async function main() {
  // The page id from the path, and the AAD of section 19.
  const page = reader.pageIdFromPath(PATH);
  check(page && text(page.bytes) === "44".repeat(16), "page id from the path");
  check(reader.pageIdFromPath(PATH + "/") !== null, "a trailing slash is accepted");
  check(reader.pageIdFromPath("/l/RERERERERERERERERERERB") === null, "a non-canonical id is refused");
  check(reader.pageIdFromPath("/p/RERERERERERERERERERERA") === null, "a public path is not a link");
  check(
    text(reader.linkAad(1, page.bytes)) ===
      "636c617564657474652d72656c617900706167652d6c696e6b007631000144444444444444444444444444444444",
    "the AAD"
  );

  // The fragment, strictly.
  const link = reader.parseFragment(FRAGMENT);
  check(link && link.version === 1 && text(link.key) === "66".repeat(32), "the vector fragment");
  check(reader.parseFragment("#k=" + KEY_TEXT + "&v=1") !== null, "any order");

  const bad = [
    "",
    "#",
    "#v=1",
    "#k=" + KEY_TEXT,
    "#v=2&k=" + KEY_TEXT,
    "#v=01&k=" + KEY_TEXT,
    "#v=1&k=" + KEY_TEXT + "&v=1",
    "#v=1&k=" + KEY_TEXT + "&x=1",
    "#v=1&k",
    "#v=1&&k=" + KEY_TEXT,
    "#v=1&k=" + KEY_TEXT + "=",
    "#v=1&k=" + KEY_TEXT.slice(0, -1) + "Z", // non-canonical trailing bits
    "#v=1&k=" + KEY_TEXT.slice(0, -1), // 31 bytes and a bit
    "#v=1&k=" + KEY_TEXT.slice(0, 40), // too short
    "#v=1&k=" + KEY_TEXT.replace("Z", "+"),
    "#v=1&k=" + KEY_TEXT.replace("Z", "/"),
    "#v=1&k=" + KEY_TEXT + "AAAA",
    "#v=1&k=%5A" + KEY_TEXT.slice(1)
  ];
  for (const f of bad) check(reader.parseFragment(f) === null, "malformed fragment " + JSON.stringify(f.length));

  // Decrypts the section 19 blob.
  const html = await reader.decryptBlob(subtle, link.key, page.bytes, BLOB);
  check(html === HTML, "decrypts the vector");

  // A changed blob, another page id, another version byte or key: refused.
  const flipped = BLOB.slice();
  flipped[40] ^= 1;
  await rejects(reader.decryptBlob(subtle, link.key, page.bytes, flipped), "a changed blob");
  const other = page.bytes.slice();
  other[0] ^= 1;
  await rejects(reader.decryptBlob(subtle, link.key, other, BLOB), "another page id");
  const v2 = BLOB.slice();
  v2[0] = 2;
  await rejects(reader.decryptBlob(subtle, link.key, page.bytes, v2), "another version byte");
  await rejects(reader.decryptBlob(subtle, new Uint8Array(32), page.bytes, BLOB), "another key");
  await rejects(reader.decryptBlob(subtle, link.key, page.bytes, BLOB.slice(0, 28)), "too short");

  // A leading byte order mark is dropped; invalid UTF-8 is refused.
  const withBom = await seal(HTML, link.key, page.bytes, true);
  check((await reader.decryptBlob(subtle, link.key, page.bytes, withBom)) === HTML, "the BOM is dropped");
  const k = await subtle.importKey("raw", link.key, { name: "AES-GCM" }, false, ["encrypt"]);
  const nonce = new Uint8Array(12);
  const badUtf8 = new Uint8Array(
    await subtle.encrypt(
      { name: "AES-GCM", iv: nonce, additionalData: reader.linkAad(1, page.bytes), tagLength: 128 },
      k,
      Uint8Array.from([0xff, 0xfe, 0x41])
    )
  );
  await rejects(
    reader.decryptBlob(subtle, link.key, page.bytes, Uint8Array.from([1, ...nonce, ...badUtf8])),
    "invalid UTF-8"
  );

  if (failures > 0) {
    console.error(failures + " failed, " + passed + " passed");
    process.exit(1);
  }
  console.log("ok " + passed);
}

main().catch((e) => {
  console.error("FAIL: " + (e && e.message));
  process.exit(1);
});
