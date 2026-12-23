#!/usr/bin/env python3
"""Regenerate lucide.bin: the repository-icon set as flattened polylines.

    python3 -I generate.py <unpacked lucide-react package dir>

The names are the lines of curated.txt that lucide-react's `icons` object
has. The package version is LUCIDE_VERSION. Format, per icon: name, NUL, u16 LE byte length, then strokes of
flags (1 closed, 2 filled), point count, and x, y in tenths of the 24 grid.
"""

import json
import math
import re
import struct
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
CURATED = HERE / "curated.txt"
LUCIDE_VERSION = "1.12.0"
STEP = 16


def pascal(name):
    return "".join(p[:1].upper() + p[1:] for p in name.split("-"))


def cubic(p0, p1, p2, p3):
    for i in range(1, STEP + 1):
        t = i / STEP
        u = 1 - t
        yield tuple(
            u**3 * a + 3 * u * u * t * b + 3 * u * t * t * c + t**3 * d
            for a, b, c, d in zip(p0, p1, p2, p3)
        )


def arc(p0, rx, ry, rot, large, sweep, p1):
    if p0 == p1:
        return
    rx, ry = abs(rx), abs(ry)
    if not rx or not ry:
        yield p1
        return
    phi = math.radians(rot)
    cos, sin = math.cos(phi), math.sin(phi)
    dx, dy = (p0[0] - p1[0]) / 2, (p0[1] - p1[1]) / 2
    x, y = cos * dx + sin * dy, -sin * dx + cos * dy
    scale = x * x / (rx * rx) + y * y / (ry * ry)
    if scale > 1:
        rx, ry = rx * math.sqrt(scale), ry * math.sqrt(scale)
    num = rx * rx * ry * ry - rx * rx * y * y - ry * ry * x * x
    den = rx * rx * y * y + ry * ry * x * x
    k = math.sqrt(max(0, num / den)) * (-1 if large == sweep else 1)
    cx, cy = k * rx * y / ry, -k * ry * x / rx
    mx, my = (p0[0] + p1[0]) / 2, (p0[1] + p1[1]) / 2
    centre = (cos * cx - sin * cy + mx, sin * cx + cos * cy + my)
    start = math.atan2((y - cy) / ry, (x - cx) / rx)
    end = math.atan2((-y - cy) / ry, (-x - cx) / rx)
    delta = end - start
    if sweep and delta < 0:
        delta += 2 * math.pi
    if not sweep and delta > 0:
        delta -= 2 * math.pi
    n = max(2, int(abs(delta) / (math.pi / 24)) + 1)
    for i in range(1, n + 1):
        a = start + delta * i / n
        ex, ey = rx * math.cos(a), ry * math.sin(a)
        yield (cos * ex - sin * ey + centre[0], sin * ex + cos * ey + centre[1])


def path(d):
    """[(points, closed)] for an SVG path."""
    out, cur = [], []
    pos = start = (0.0, 0.0)
    cmd, last_c, last_q, i = None, None, None, 0

    def skip():
        nonlocal i
        while i < len(d) and d[i] in " ,\n\t":
            i += 1

    def num():
        nonlocal i
        skip()
        m = re.compile(r"[-+]?(\d*\.\d+|\d+\.?)([eE][-+]?\d+)?").match(d, i)
        i = m.end()
        return float(m.group())

    def flag():
        nonlocal i
        skip()
        i += 1
        return d[i - 1] == "1"

    def flush(closed):
        nonlocal cur
        if cur:
            out.append((cur, closed))
        cur = []

    while True:
        skip()
        if i >= len(d):
            break
        if d[i].isalpha():
            cmd = d[i]
            i += 1
        rel = cmd.islower()
        c = cmd.upper()

        def point():
            x, y = num(), num()
            return (pos[0] + x, pos[1] + y) if rel else (x, y)

        if c == "Z":
            flush(True)
            pos = start
            cmd = None
            continue
        if c == "M":
            p = point()
            flush(False)
            pos = start = p
            cur = [pos]
            cmd = "l" if rel else "L"
            continue
        if not cur:
            cur = [pos]
        cn = qn = None
        if c in "LHV":
            if c == "L":
                pos = point()
            elif c == "H":
                pos = (num() + (pos[0] if rel else 0), pos[1])
            else:
                pos = (pos[0], num() + (pos[1] if rel else 0))
            cur.append(pos)
        elif c in "CS":
            if c == "C":
                p1 = point()
            else:
                p1 = tuple(2 * a - b for a, b in zip(pos, last_c)) if last_c else pos
            p2, p3 = point(), point()
            cur.extend(cubic(pos, p1, p2, p3))
            pos, cn = p3, p2
        elif c in "QT":
            if c == "Q":
                q = point()
            else:
                q = tuple(2 * a - b for a, b in zip(pos, last_q)) if last_q else pos
            end = point()
            p1 = tuple(a + 2 / 3 * (b - a) for a, b in zip(pos, q))
            p2 = tuple(a + 2 / 3 * (b - a) for a, b in zip(end, q))
            cur.extend(cubic(pos, p1, p2, end))
            pos, qn = end, q
        elif c == "A":
            rx, ry, rot = num(), num(), num()
            large, sweep = flag(), flag()
            end = point()
            cur.extend(arc(pos, rx, ry, rot, large, sweep, end))
            pos = end
        else:
            raise ValueError(f"command {cmd} in {d}")
        last_c, last_q = cn, qn
    flush(False)
    return out


def shape(tag, a):
    f = lambda k, v=0.0: float(a.get(k, v))
    if tag == "path":
        return path(a["d"])
    if tag == "line":
        return [([(f("x1"), f("y1")), (f("x2"), f("y2"))], False)]
    if tag in ("polyline", "polygon"):
        n = [float(v) for v in re.split(r"[ ,]+", a["points"].strip())]
        return [(list(zip(n[::2], n[1::2])), tag == "polygon")]
    if tag in ("circle", "ellipse"):
        cx, cy = f("cx"), f("cy")
        rx, ry = f("rx", a.get("r", 0)), f("ry", a.get("r", 0))
        n = 32
        pts = [
            (cx + rx * math.cos(2 * math.pi * i / n), cy + ry * math.sin(2 * math.pi * i / n))
            for i in range(n)
        ]
        return [(pts, True)]
    if tag == "rect":
        x, y, w, h = f("x"), f("y"), f("width"), f("height")
        r = min(f("rx", a.get("ry", 0)), w / 2, h / 2)
        if not r:
            return [([(x, y), (x + w, y), (x + w, y + h), (x, y + h)], True)]
        d = (
            f"M{x + r} {y}h{w - 2 * r}a{r} {r} 0 0 1 {r} {r}v{h - 2 * r}"
            f"a{r} {r} 0 0 1 {-r} {r}h{2 * r - w}a{r} {r} 0 0 1 {-r} {-r}"
            f"v{2 * r - h}a{r} {r} 0 0 1 {r} {-r}z"
        )
        return path(d)
    raise ValueError(tag)


def simplify(pts, tolerance=0.1):
    """Douglas-Peucker."""
    if len(pts) < 3:
        return pts
    (ax, ay), (bx, by) = pts[0], pts[-1]
    length = math.hypot(bx - ax, by - ay)

    def away(p):
        if not length:
            return math.hypot(p[0] - ax, p[1] - ay)
        return abs((bx - ax) * (ay - p[1]) - (ax - p[0]) * (by - ay)) / length

    far = max(range(1, len(pts) - 1), key=lambda i: away(pts[i]))
    if away(pts[far]) <= tolerance:
        return [pts[0], pts[-1]]
    return simplify(pts[: far + 1])[:-1] + simplify(pts[far:])


def encode(nodes):
    data = bytearray()
    for tag, attrs in nodes:
        filled = attrs.get("fill") == "currentColor"
        for pts, closed in shape(tag, attrs):
            if closed:
                pts = simplify(pts + [pts[0]])[:-1]
            else:
                pts = simplify(pts)
            q = []
            for p in pts:
                v = tuple(min(255, max(0, round(c * 10))) for c in p)
                if not q or q[-1] != v:
                    q.append(v)
            # A dot: a stroke too short to see, round-capped.
            if len(q) == 2 and math.dist(*q) <= 1:
                q = q[:1]
            assert q and len(q) < 256, "stroke too long"
            data += bytes([int(closed) | (2 if filled else 0), len(q)])
            for v in q:
                data += bytes(v)
    return bytes(data)


def main(package):
    version = json.loads((Path(package) / "package.json").read_text())["version"]
    if version != LUCIDE_VERSION:
        sys.exit(f"lucide-react {LUCIDE_VERSION} expected, got {version}")
    icons = Path(package) / "dist/esm/icons"
    index = dict(
        (m.group(1), m.group(2))
        for m in re.finditer(
            r"default as (\w+) \} from '\./([\w-]+)\.mjs'", (icons / "index.mjs").read_text()
        )
    )
    lines = CURATED.read_text().splitlines()
    names = [line.strip() for line in lines if line.strip() and not line.startswith("#")]
    out = bytearray()
    count = 0
    for name in dict.fromkeys(names):
        file = index.get(pascal(name))
        if not file:
            continue
        text = (icons / f"{file}.mjs").read_text()
        body = text[text.index("const __iconNode = ") : text.index("createLucideIcon(\"")]
        nodes = []
        for m in re.finditer(r'\[\s*"(\w+)",\s*\{(.*?)\}\s*\]', body, re.S):
            attrs = dict(re.findall(r'(\w+): "([^"]*)"', m.group(2)))
            nodes.append((m.group(1), attrs))
        data = encode(nodes)
        assert data, name
        out += name.encode() + b"\0" + struct.pack("<H", len(data)) + data
        count += 1
    (HERE / "lucide.bin").write_bytes(out)
    print(f"{count} icons, {len(out)} bytes, {len(out) / count:.0f} per icon")


main(sys.argv[1])
