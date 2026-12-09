"""Release-form probe: mounts an iframe with DocumentFrame's exact attributes.

usage: python3 -I probe_raw.py <debug_port> <probe-file> <doc-id> <version> [wait_ms] [src-override]
"""
import json, os, subprocess, sys, time

here = os.path.dirname(os.path.abspath(__file__))
port, probe, doc_id, version = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])
wait_ms = int(sys.argv[5]) if len(sys.argv) > 5 else 6000
src = sys.argv[6] if len(sys.argv) > 6 else f"claudette-doc://{doc_id}/v{version}"
html = open(os.path.join(here, "probes", probe)).read()
html = html.replace("CONFIG_ID", json.dumps(doc_id)).replace("CONFIG_V", str(version))

js = r"""
const ID = %(id)s, V = %(v)d, HTML = %(html)s, SRC = %(src)s;
await window.__CLAUDETTE_INVOKE__('debug_put_document', { documentId: ID, version: V, html: HTML });
document.getElementById('__probe_host')?.remove();
const host = document.createElement('div');
host.id = '__probe_host';
host.style.cssText = 'position:fixed;left:40px;top:60px;width:700px;height:500px;z-index:99999;background:white;border:2px solid red';
document.body.appendChild(host);
const seen = { probe: null, raw: [], violations: [], loads: 0 };
document.addEventListener('securitypolicyviolation', (e) => seen.violations.push(e.violatedDirective + ' ' + e.blockedURI));
window.addEventListener('message', (e) => {
  if (e.source !== frame.contentWindow) return;
  const d = e.data;
  if (d && d.probe === 'results') seen.probe = d.results; else seen.raw.push(JSON.stringify(d).slice(0, 160));
});
const frame = document.createElement('iframe');
frame.setAttribute('sandbox', 'allow-scripts allow-popups');
frame.setAttribute('referrerpolicy', 'no-referrer');
frame.style.cssText = 'width:100%%;height:100%%;border:0';
frame.addEventListener('load', () => { seen.loads++; });
frame.src = SRC;
host.appendChild(frame);
const topBefore = location.href;
window.__probeRead = () => JSON.stringify({ parent: location.href, topUnchanged: location.href === topBefore, loads: seen.loads, violations: seen.violations, probe: seen.probe, messages: seen.raw }, null, 2);
return 'mounted ' + SRC + ' in ' + location.href;
""" % {"id": json.dumps(doc_id), "v": version, "html": json.dumps(html), "src": json.dumps(src)}

env = dict(os.environ, CLAUDETTE_DEBUG_PORT=port)
script = os.path.join(here, "..", "..", "..", "..", ".claude", "skills", "claudette-debug", "scripts", "debug-eval.sh")
out = subprocess.run([script], input=js, capture_output=True, text=True, env=env, timeout=60)
print(out.stdout or out.stderr)
time.sleep(wait_ms / 1000)
out = subprocess.run([script], input="return window.__probeRead()", capture_output=True, text=True, env=env, timeout=60)
print(out.stdout or out.stderr)
