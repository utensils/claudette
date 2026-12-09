"""Drive isolation probes in the running dev webview.

usage: python3 -I probe.py <debug_port> <probe-file> <doc-id> <version> [wait_ms] [url_form]
Stores the probe HTML through the dev-only debug_put_document command, mounts the
real DocumentFrame (imported through Vite) in an overlay, waits, and prints the
probe results plus what the parent observed.
"""
import json, os, subprocess, sys

here = os.path.dirname(os.path.abspath(__file__))
port, probe, doc_id, version = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])
wait_ms = int(sys.argv[5]) if len(sys.argv) > 5 else 8000
html = open(os.path.join(here, "probes", probe)).read()
html = html.replace("CONFIG_ID", json.dumps(doc_id)).replace("CONFIG_V", str(version))

js = r"""
const ID = %(id)s, V = %(v)d, HTML = %(html)s, WAIT = %(wait)d;
await window.__CLAUDETTE_INVOKE__('debug_put_document', { documentId: ID, version: V, html: HTML });
const src = await (await fetch('/src/components/documents/DocumentFrame.tsx')).text();
const dep = (name) => { const m = src.match(new RegExp('from "(/node_modules/\\.vite/deps/' + name + '\\.js[^"]*)"')); return m && m[1]; };
const reactPath = dep('react'), clientPath = src.match(/\/node_modules\/\.vite\/deps\/react-dom_client\.js[^"]*/);
const React = (await import(reactPath)).default;
const client = await import(clientPath ? clientPath[0] : '/node_modules/.vite/deps/react-dom_client.js');
const { DocumentFrame } = await import('/src/components/documents/DocumentFrame.tsx');
document.getElementById('__probe_host')?.remove();
const host = document.createElement('div');
host.id = '__probe_host';
host.style.cssText = 'position:fixed;left:40px;top:60px;width:700px;height:600px;z-index:99999;background:white;border:2px solid red;overflow:auto';
document.body.appendChild(host);
const seen = { selection: [], openLink: [], probe: null, raw: [], loads: 0 };
const onMsg = (e) => {
  const d = e.data;
  if (d && d.probe === 'results') seen.probe = d.results;
  else seen.raw.push(JSON.stringify(d).slice(0, 200));
};
window.addEventListener('message', onMsg);
const topBefore = location.href;
const root = (client.createRoot ?? client.default.createRoot)(host);
root.render(React.createElement(DocumentFrame, {
  documentId: ID, version: V, title: 'probe', autoHeight: true,
  onSelection: (s) => seen.selection.push(s),
  ...(window.__probeDefaultLinks ? {} : { onOpenLink: (u) => seen.openLink.push(u) }),
}));
await new Promise((r) => setTimeout(r, 300));
const frame = host.querySelector('iframe');
frame.addEventListener('load', () => { seen.loads++; });
window.__probeFrame = frame;
window.__probeRead = () => JSON.stringify({
  src: frame.getAttribute('src'), sandbox: frame.getAttribute('sandbox'),
  frameHeight: frame.style.height, loadsAfterMount: seen.loads,
  topUnchanged: location.href === topBefore, appDocVisible: !!document.getElementById('root'),
  windowsOpenedHere: typeof window.__TAURI_INTERNALS__,
  selection: seen.selection, openLink: seen.openLink, probe: seen.probe, otherMessages: seen.raw,
}, null, 2);
return 'mounted ' + frame.getAttribute('src');
""" % {"id": json.dumps(doc_id), "v": version, "html": json.dumps(html), "wait": wait_ms}

env = dict(os.environ, CLAUDETTE_DEBUG_PORT=port)
script = os.path.join(here, "..", "..", "..", "..", ".claude", "skills", "claudette-debug", "scripts", "debug-eval.sh")
out = subprocess.run([script], input=js, capture_output=True, text=True, env=env, timeout=60)
print(out.stdout or out.stderr)
import time
time.sleep(wait_ms / 1000)
out = subprocess.run([script], input="return window.__probeRead()", capture_output=True, text=True, env=env, timeout=60)
print(out.stdout or out.stderr)
