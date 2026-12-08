"""usage: python3 -I topnav.py <debug_port>  (navigates the app's top frame to a document, then checks for side effects)"""
import json, os, subprocess, sys, time
here = os.path.dirname(os.path.abspath(__file__)); port = sys.argv[1]
script = os.path.join(here, "..", "..", "..", "..", ".claude", "skills", "claudette-debug", "scripts", "debug-eval.sh")
env = dict(os.environ, CLAUDETTE_DEBUG_PORT=port)
def ev(js):
    o = subprocess.run([script], input=js, capture_output=True, text=True, env=env, timeout=60); return (o.stdout or o.stderr).strip()
app_url = ev("return location.origin + '/'")
print("app:", app_url)
html = open(os.path.join(here, "probes", "topnav.html")).read().replace("APP_URL", app_url)
print("put:", ev("await window.__CLAUDETTE_INVOKE__('debug_put_document',{documentId:'66666666-6666-4666-8666-666666666666',version:1,html:%s}); setTimeout(()=>{location.href='claudette-doc://66666666-6666-4666-8666-666666666666/v1'},100); return 'navigating from ' + location.href;" % json.dumps(html)))
time.sleep(8)
print("after:", ev("return decodeURIComponent(location.href)"))
print("side effect:", ev("""
const seen = [];
addEventListener('message', (e) => seen.push(JSON.stringify(e.data)));
const f = document.createElement('iframe'); f.sandbox = 'allow-scripts'; f.src = 'claudette-doc://77777777-7777-4777-8777-777777777777/v1';
document.body.appendChild(f);
await new Promise((r) => setTimeout(r, 1500)); f.remove();
return JSON.stringify(seen.filter((s) => s.includes('topnav')));"""))
