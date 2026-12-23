"""Show a probe document in the native app's web view and report what it did.

usage: python3 -I probe.py <debug_port> <probe-file> [wait_ms] [--click] [--top]

Needs the app started with `--debug-port` (a debug build, or the
`debug-server` feature) and a visible window. Publishes a stub document in the
app's database (use a throwaway one), serves the probe in its place and opens it
in the library reader.

  --click  click the middle of the page after one second (a real gesture)
  --top    after the page has loaded, try to make it the view's top level

Prints what the document reported (`probe`), every message the frame posted
with what the app's gate made of it (`messages`), `blocked_navigations` and
the open confirmation (`confirm`).
"""
import itertools, json, os, socket, sys, time

here = os.path.dirname(os.path.abspath(__file__))
args = [a for a in sys.argv[1:] if not a.startswith("--")]
flags = {a for a in sys.argv[1:] if a.startswith("--")}
port, probe = int(args[0]), args[1]
wait = (int(args[2]) if len(args) > 2 else 8000) / 1000

conn = socket.create_connection(("127.0.0.1", port), timeout=40)
replies = conn.makefile("r", encoding="utf-8")
ids = itertools.count(1)


def call(cmd, **params):
    line = json.dumps({"id": next(ids), "cmd": cmd, "params": params})
    conn.sendall((line + "\n").encode())
    reply = json.loads(replies.readline())
    if not reply["ok"]:
        sys.exit(f"{cmd}: {reply['error']}")
    return reply.get("result")


with open(os.path.join(here, "probes", probe), encoding="utf-8") as f:
    html = f.read()
call("window")
doc = call("probe_document", name=probe, html=html)
call("open_document", id=doc["id"])
if "--click" in flags:
    time.sleep(1)
    pages = call("probe_report")["pages"]
    if not pages:
        sys.exit("no web view is shown")
    x, y, w, h = pages[0]
    for phase in ("down", "up"):
        call("native_mouse", phase=phase, x=x + w / 2, y=y + h / 2)
if "--top" in flags:
    time.sleep(2)
    call("probe_top_load", id=doc["id"])
time.sleep(wait)

report = call("probe_report")
results = None
for message in report["messages"]:
    data = json.loads(message["raw"]).get("data")
    if message["raw"] == '{"loaded":true}':
        continue
    if isinstance(data, dict) and data.get("probe") == "results":
        results = data["results"]
        message["raw"] = "(probe results, below)"
loads = sum(m["raw"] == '{"loaded":true}' for m in report["messages"])
report["messages"] = [m for m in report["messages"] if m["raw"] != '{"loaded":true}']
print(json.dumps({"probe": results, "frame_loads": loads, **report}, indent=2))
