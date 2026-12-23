#!/usr/bin/env bash
# Send one command to a dev build's automation server and print the result.
# Usage: debug.sh <cmd> [params-json]      e.g. debug.sh state
#        debug.sh select_workspace '{"workspace_id":"..."}'
# The port is $CLAUDETTE_EGUI_DEBUG_PORT, else the discovery file that
# scripts/dev.sh wrote for this worktree, else the only live one.
set -euo pipefail

[[ $# -ge 1 ]] || { echo "usage: $0 <cmd> [params-json]" >&2; exit 2; }

exec python3 -I - "$PWD" "${TMPDIR:-/tmp}/claudette-dev" "$@" <<'PY'
import glob, json, os, socket, sys

cwd, directory, cmd, *rest = sys.argv[1:]


def alive(pid):
    if os.name == "nt":
        return True
    try:
        os.kill(pid, 0)
    except PermissionError:
        return True
    except OSError:
        return False
    return True


def port():
    if os.environ.get("CLAUDETTE_EGUI_DEBUG_PORT"):
        return int(os.environ["CLAUDETTE_EGUI_DEBUG_PORT"])
    live = []
    for path in glob.glob(os.path.join(directory, "*.json")):
        try:
            with open(path, encoding="utf-8-sig") as f:
                entry = json.load(f)
            # The app's own peer records (egui-<pid>.json) have no port.
            if entry.get("debug_port") and alive(int(entry["pid"])):
                live.append(entry)
        except (OSError, ValueError, KeyError):
            continue
    here = os.path.realpath(cwd) + os.sep
    mine = [e for e in live if here.startswith(os.path.realpath(e["cwd"]) + os.sep)]
    found = mine if len(mine) == 1 else live
    if len(found) == 1:
        return int(found[0]["debug_port"])
    if not found:
        sys.exit("no dev instance found: start one with `make dev`")
    for e in found:
        print({k: e.get(k) for k in ("pid", "debug_port", "branch", "cwd")}, file=sys.stderr)
    sys.exit("several dev instances: set CLAUDETTE_EGUI_DEBUG_PORT")


try:
    params = json.loads(rest[0]) if rest else {}
except ValueError as e:
    sys.exit(f"params are not JSON: {e}")

with socket.create_connection(("127.0.0.1", port()), timeout=5) as conn:
    conn.settimeout(90)
    conn.sendall((json.dumps({"id": 1, "cmd": cmd, "params": params}) + "\n").encode())
    reply = json.loads(conn.makefile("rb").readline())

if not reply.get("ok"):
    sys.exit(f"error: {reply.get('error')}")
print(json.dumps(reply.get("result"), indent=2, ensure_ascii=False))
PY
