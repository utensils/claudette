// Claudette document bridge. Injected into every served document and never
// stored. It runs in a sandboxed frame with an opaque origin, so the only way
// it can reach the app is postMessage. It sends exactly four kinds of
// message, and none of them is trusted: the document's own scripts share this
// window and can post anything, so the app validates every message.
//
//   height     { height }    the document's height in CSS pixels
//   selection  { quote }     the selected text ("" when cleared)
//   open-link  { url }       an http(s) link the user clicked
//   choice     { optionId, optionName, caption }
//                            Choose clicked in a cd-choice block (the kit
//                            dispatches "claudette-doc-choice" on the
//                            document; see documentChoice.ts)
//
// The app never sends anything back.
(function (CONFIG) {
  "use strict";
  var app = window.parent;
  if (!app || app === window) return;

  function post(kind, fields) {
    var message = {
      claudetteDoc: 1,
      kind: kind,
      documentId: CONFIG.documentId,
      version: CONFIG.version
    };
    for (var key in fields) message[key] = fields[key];
    // The frame cannot know the app's origin (it differs by platform and in
    // dev), and nothing here is secret: the document already holds it.
    app.postMessage(message, "*");
  }

  // ---- height ---------------------------------------------------------------
  var lastHeight = -1;
  var measuring = false;
  function measure() {
    measuring = false;
    var root = document.documentElement;
    if (!root) return;
    var height = Math.ceil(root.scrollHeight);
    if (height !== lastHeight) {
      lastHeight = height;
      post("height", { height: height });
    }
  }
  function scheduleMeasure() {
    if (measuring) return;
    measuring = true;
    requestAnimationFrame(measure);
  }
  if (typeof ResizeObserver === "function") {
    new ResizeObserver(scheduleMeasure).observe(document.documentElement);
  }
  window.addEventListener("load", scheduleMeasure);
  scheduleMeasure();

  // ---- selection ------------------------------------------------------------
  var MAX_QUOTE = 2000;
  var selectionTimer = null;
  var lastQuote = "";
  document.addEventListener("selectionchange", function () {
    clearTimeout(selectionTimer);
    selectionTimer = setTimeout(function () {
      var selection = window.getSelection();
      var quote = selection ? String(selection).replace(/\s+/g, " ").trim() : "";
      quote = quote.slice(0, MAX_QUOTE);
      if (quote === lastQuote) return;
      lastQuote = quote;
      post("selection", { quote: quote });
    }, 250);
  });

  // ---- links ----------------------------------------------------------------
  // A plain link would navigate the frame away from the document, and the
  // sandbox gives popups no window. In-page anchors keep working; http(s)
  // links are handed to the app, which opens them in the system browser;
  // everything else is dropped.
  document.addEventListener(
    "click",
    function (event) {
      var target = event.target;
      if (!(target instanceof Element)) return;
      var link = target.closest("a[href]");
      if (!link) return;
      var href = link.getAttribute("href") || "";
      if (href.charAt(0) === "#") return;
      event.preventDefault();
      var url;
      try {
        url = new URL(link.href);
      } catch (e) {
        return;
      }
      if (url.protocol === "http:" || url.protocol === "https:") {
        post("open-link", { url: url.href });
      }
    },
    true
  );

  // ---- choice ---------------------------------------------------------------
  // The app puts the pick in the chat composer as a pill; it never sends it.
  document.addEventListener("claudette-doc-choice", function (event) {
    var d = event && event.detail;
    if (!d || typeof d !== "object") return;
    if (
      typeof d.optionId !== "string" ||
      typeof d.optionName !== "string" ||
      typeof d.caption !== "string"
    ) {
      return;
    }
    post("choice", { optionId: d.optionId, optionName: d.optionName, caption: d.caption });
  });
})(__CLAUDETTE_BRIDGE_CONFIG__);
