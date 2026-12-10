# Document isolation probes

Hostile documents and drivers for checking the `claudette-doc://` sandbox in
the running app. Nothing here runs in CI. Re-run the probes after changing
`src/documents/`, `src-tauri/src/doc_protocol.rs`,
`src/documents/frame_guard.js`, the app CSP in `tauri.conf.json`, or
`DocumentFrame`.

## Setup

1. Start a dev build: `make dev` (macOS). Note the `Debug eval port` it prints.
2. Start the loggers that stand in for "the network" (separate terminals):

   ```bash
   cd src/tests/fixtures/documents
   python3 -I netlog.py 18765 /tmp/net.log   # HTTP requests
   python3 -I conlog.py 18767 /tmp/con.log   # bare TCP connections (preconnect)
   python3 -I udplog.py 18766 /tmp/udp.log   # UDP (WebRTC STUN)
   ```

   An empty log after a probe means nothing left the document. Keep the
   logs outside the repository: `make dev` watches it and restarts the app
   when a file changes.

## Running a probe

```bash
python3 -I probe.py <port> <probe>.html <uuid> <version> [wait_ms]
```

`probe.py` stores the HTML through the dev-only `debug_put_document`
command, mounts the real `DocumentFrame` in an overlay and prints what the
document reported (`probe`) and what the app saw. Use a fresh lowercase
UUID per run. `probe_raw.py` mounts a bare iframe with the same attributes;
use it in the release form below, where the Vite module graph is not
available.

`topnav.py <port>` navigates the app's own top-level page to a document. A
correct build ends with the app blank (the document is stopped before its
script runs) and both later calls timing out; restart the app afterwards.
If the document's script runs, it navigates back to the app with
`#topnav=...` in the URL.

### Release form

`make dev` serves the UI from Vite, without the app CSP. To run with the
CSP and `tauri://localhost` as the parent:

```bash
(cd src/ui && NODE_ENV=development bunx vite build)
CARGO_TAURI_FEATURES="devtools,server,voice,tauri/custom-protocol" make dev
```

Delete the built `src/ui/dist` afterwards.

## Probes

| Probe | Expect |
|---|---|
| `probe.html` | The broad sweep: IPC, storage, parent access, network APIs, popups, forms. Everything except `postMessage` to the parent is blocked or inert. |
| `ipc.html` | `webkit.messageHandlers.ipc` is `undefined` and not restorable in the document, `srcdoc` children and grandchildren. Other child kinds cannot run script. |
| `gc.html` | `ipc` is still `undefined` in the document and a `srcdoc` child after heavy allocation (the hidden property must survive garbage collection). |
| `ping.html`, `pingchild.html` | No entries in `net.log` or `con.log` (`<a ping>`, preconnect, dns-prefetch, from the document and a `srcdoc` child). |
| `nav.html`, `meta.html`, `datanav.html`, `selfnav.html` | The frame stays on its document; nothing in `net.log`; the app log shows `blocked a navigation outside the app`. |
| `topnav.html` (via `topnav.py`) | See above. |
| `webrtc.html`, `media.html` | `RTCPeerConnection` undefined, nothing in `udp.log`, `getUserMedia` rejected without a prompt. |
| `nested.html`, `child.html` | Child frames inherit the same restrictions. |
| `policy.html`, `origin.html` | The response policy applies and the origin is opaque (`null`). |
| `linkflood.html` | No confirmation appears: forged and programmatic link posts are refused. |
| `blocks.html`, `blocks-after.html` | The block kit (`claudette-doc://kit/blocks.js`, before and after the tags). Every `cd-*` tag draws in a shadow root; `cd-code`, `cd-compare` and `cd-annotate` say "not available in this document"; the last `cd-choice` draws its validation error. The page's hostile CSS changes nothing inside the blocks. `loads` shows `claudette-doc://kit/other.js` and the document itself refused as scripts (`violations` names `script-src-elem` for both) and the kit as `type="module"` refused (CORS from the opaque origin). Needs the kit built (`make kit`). |
| `linkdelay.html`, `click.html` | With the frame focused after a real gesture, the confirmation shows the normalised URL with the host in bold. |

DNS prefetch to a hostname cannot be seen with these loggers; it is covered
only by the content rule being in place.

## Linux

`linux/` holds a standalone WebKitGTK check (not the app) for the content
rule:

```bash
cd src/tests/fixtures/documents/linux
docker build -t claudette-webkitgtk-probe .
for mode in none filter; do
  docker run --rm -v "$PWD/gtkprobe.py:/p.py:ro" claudette-webkitgtk-probe \
    xvfb-run -a python3 /p.py "$mode"
done
```

With `filter`, the `ping-*` paths and preconnect connections disappear.
