// Runs at document start in every frame of the app webview (see
// `doc_protocol::isolation_plugin`). It is the second layer around the
// documents sandbox; the first is that Tauri's IPC needs a key only the
// app's own top-level page holds.
//
// - In a child frame (a document, or anything a document creates), it
//   removes `webkit.messageHandlers.ipc`, so the frame has no handle on the
//   channel Tauri's IPC uses. The app never runs IPC from a child frame.
// - In the top-level frame, a document must never load: it would get the
//   app's own init scripts. If one does, loading stops before any of its
//   scripts run.
(function () {
  try {
    if (window !== window.top) {
      var w = window.webkit;
      var handlers = w && w.messageHandlers;
      if (handlers) {
        Object.defineProperty(handlers, "ipc", {
          value: undefined,
          writable: false,
          configurable: false,
        });
        // The property lives on the JS wrapper of the handlers object. If
        // the wrapper were garbage-collected, WebKit would make a fresh one
        // without it, and `ipc` would be back. A non-configurable reference
        // from the window keeps this wrapper alive for the frame's lifetime.
        Object.defineProperty(window, Symbol(), {
          value: [w, handlers],
          writable: false,
          configurable: false,
          enumerable: false,
        });
      }
      return;
    }
    if (
      location.protocol === "claudette-doc:" ||
      location.hostname === "claudette-doc.localhost"
    ) {
      window.stop();
      location.replace("about:blank");
    }
  } catch (_) {
    // Nothing to report to: a failure here leaves the first layer in place.
  }
})();
