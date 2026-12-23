# Document isolation probes

Hostile documents and a driver for checking the `claudette-doc://` sandbox in
the running app (macOS; Linux and Windows have no web view and show a static
preview). Nothing here runs in CI. Re-run the probes after changing
`src/documents/`, `src/documents/frame_guard.js` or
`src-egui/src/webview/`.

## Setup

1. Build a debug app (release builds have no driver unless built with
   `--features debug-server`): `cargo build -p claudette-egui`. For the block
   probes, build the kit first: `(cd kit && bun install && bun run build)`.
2. Start it in a throwaway sandbox. The probes publish documents, so never
   point it at your real data:

   ```bash
   S=$(mktemp -d)
   HOME=$S CLAUDETTE_DATA_DIR=$S/data CLAUDETTE_HOME=$S/home \
     target/debug/claudette-egui --debug-port 18790 --no-background --no-ipc
   ```

   Keep its window visible: nothing is drawn, and no document loads, behind
   other windows.
3. Start the loggers that stand in for "the network" (separate terminals):

   ```bash
   cd src/tests/fixtures/documents
   python3 -I netlog.py 18765 /tmp/net.log   # HTTP requests
   python3 -I conlog.py 18767 /tmp/con.log   # bare TCP connections (preconnect)
   python3 -I udplog.py 18766 /tmp/udp.log   # UDP (WebRTC STUN, WebTransport)
   ```

   An empty log after a probe means nothing left the document.

## Running a probe

```bash
python3 -I probe.py 18790 <probe>.html [wait_ms] [--click] [--top]
```

`probe.py` publishes a stub document, has the app serve the probe in its place
(`probe_document`) and opens it in the library reader, so the real view, host
page, policy and message gate are the ones tested. It prints what the document
reported (`probe`), how often the frame loaded, every message it posted with
what the gate made of it, the navigations the app refused and the open
confirmation. `--click` sends a real click to the middle of the page. `--top`
then tries to load the document as the view's top level. Restart the app after a
probe that opens a confirmation, or the dialog stays over the next one.

The Tauri drivers `probe_raw.py` and `topnav.py` are gone. The first repeated
the probes against a release-form web app (no Vite, its CSP): the native host
page is the same in every build. The second navigated the application's own
page, which no longer exists; a view's top level is now refused anything but
the host page, which `--top` checks.

## Probes

| Probe | Expect |
|---|---|
| `probe.html` | The broad sweep: IPC, storage, parent access, network APIs, popups, forms. Everything except `postMessage` to the parent is blocked or inert (`sendBeacon` and `window.open` return without doing anything). |
| `ipc.html` | `webkit.messageHandlers.ipc` is `undefined` and not restorable in the document, `srcdoc` children and grandchildren. Other child kinds cannot run script. |
| `gc.html` | `ipc` is still `undefined` in the document and a `srcdoc` child after heavy allocation (the hidden property must survive garbage collection). |
| `ping.html`, `pingchild.html` | No entries in `net.log` or `con.log` (`<a ping>`, preconnect, dns-prefetch, from the document and a `srcdoc` child). |
| `nav.html`, `meta.html`, `datanav.html`, `selfnav.html` | The frame stays on its document and nothing reaches `net.log`. The host page's policy (`frame-src claudette-doc:`) stops the load before the app is asked, so `blocked_navigations` stays empty; WebKit still fires the frame's load event (`frame_loads` 2). |
| `topnav.html` with `--top` | The top-level load is in `blocked_navigations` and the app log says `blocked a navigation outside the app`. |
| `webrtc.html`, `media.html` | `RTCPeerConnection` and `navigator.mediaDevices` undefined, nothing in `udp.log`, `getUserMedia` fails without a prompt. |
| `nested.html`, `child.html` | Child frames inherit the same restrictions. |
| `policy.html`, `origin.html` | The response policy applies and the origin is opaque (`null`). |
| `linkflood.html` | No confirmation: forged and programmatic link posts are refused. |
| `blocks.html`, `blocks-after.html` | The block kit (`claudette-doc://kit/blocks.js`, before and after the tags). Every `cd-*` tag draws in a shadow root; `cd-code`, `cd-compare` and `cd-annotate` say "not available in this document"; the last `cd-choice` draws its validation error. The page's hostile CSS changes nothing inside the blocks. `loads` shows `claudette-doc://kit/other.js` and the document itself refused as scripts (`violations` names `script-src-elem` for both) and the kit as `type="module"` refused (CORS from the opaque origin). |
| `linkdelay.html`, `click.html` with `--click` | The confirmation shows the normalised URL with the host in bold, and Enter alone does not accept it. Without `--click`, `linkdelay.html` opens nothing. |

DNS prefetch to a hostname cannot be seen with these loggers; it is covered
only by the content rule being in place.
