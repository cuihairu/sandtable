#!/usr/bin/env python3
"""Text-width audit for the architecture SVGs.

Measures every <text> element against its node's container shape (rect /
cylinder path / ellipse) using DejaVu Sans (bold when font-weight >= 600)
for Latin and Noto Sans CJK for CJK. DejaVu is the widest font in the
declared stack, so a pass here means no overflow in practice.

Usage: python3 scripts/audit-svg-text.py [tolerance_px] file.svg [...]
Exit 0 when no text ink overflows its container or the canvas.
Requires Pillow and the DejaVu / Noto CJK system fonts.
"""
import re
import sys
import xml.etree.ElementTree as ET

from PIL import ImageFont

NS = "http://www.w3.org/2000/svg"
LATIN = "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"
LATIN_BOLD = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"
CJK = "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc"
CJK_BOLD = "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc"

_cache = {}


def font_for(text, size, bold):
    has_cjk = any(ord(c) > 0x2E80 for c in text)
    path = (CJK_BOLD if bold else CJK) if has_cjk else (LATIN_BOLD if bold else LATIN)
    key = (path, round(size))
    if key not in _cache:
        _cache[key] = ImageFont.truetype(path, round(size))
    return _cache[key]


def twidth(text, size, bold):
    return font_for(text, size, bold).getlength(text)


def num(el, name, default=0.0):
    v = el.get(name)
    try:
        return float(v) if v not in (None, "") else default
    except ValueError:
        return default


def path_box(d):
    """Bounding box of a cylinder path: M<x> <y> A<rx> <ry> ... V<y2> A ... Z."""
    m = re.match(r"M([\d.]+) ([\d.]+) A([\d.]+) ([\d.]+)", d)
    if not m:
        return None
    x, y, rx, ry = map(float, m.groups())
    v = re.findall(r"V([\d.]+)", d)
    y2 = float(v[0]) if v else y
    return (x, min(y, y2) - ry, 2 * rx, abs(y2 - y) + 2 * ry)


def shape_box(group):
    """Container = the largest-area shape in the group (rect / cylinder / ellipse)."""
    best = None
    for sh in group:
        tag = sh.tag.split("}")[-1]
        if tag == "rect":
            box = (num(sh, "x"), num(sh, "y"), num(sh, "width"), num(sh, "height"))
        elif tag == "path":
            box = path_box(sh.get("d", ""))
        elif tag == "ellipse":
            w, h = 2 * num(sh, "rx"), 2 * num(sh, "ry")
            box = (num(sh, "cx") - w / 2, num(sh, "cy") - h / 2, w, h)
        else:
            continue
        if box is None:
            continue
        if best is None or box[2] * box[3] > best[0]:
            best = (box[2] * box[3], box)
    return best[1] if best else None


def find_group(root, el):
    for g in root.iter(f"{{{NS}}}g"):
        if el in list(g):
            return g
    return None


def audit(path, tol):
    root = ET.parse(path).getroot()
    vb_w, vb_h = num(root, "width"), num(root, "height")
    print(f"== {path} (canvas {vb_w:.0f}x{vb_h:.0f})")
    bad = 0
    for t in root.iter(f"{{{NS}}}text"):
        content = "".join(t.itertext()).strip()
        if not content:
            continue
        size = num(t, "font-size", 14)
        weight = t.get("font-weight", "")
        bold = weight not in ("", "400", "500", "normal")
        x, y = num(t, "x"), num(t, "y")
        anchor = t.get("text-anchor", "start")
        w = twidth(content, size, bold)
        if anchor == "middle":
            left, right = x - w / 2, x + w / 2
        elif anchor == "end":
            left, right = x - w, x
        else:
            left, right = x, x + w
        top, bottom = y - size, y

        g = find_group(root, t)
        box = shape_box(g) if g is not None else None
        if box:
            bx, by, bw, bh = box
            pads = (left - bx, bx + bw - right, top - by, by + bh - bottom)
            if min(pads) < -tol:
                bad += 1
                print(f"  [OVERFLOW] '{content[:46]}' sz={size:.0f} w={w:.1f} pads="
                      + ",".join(f"{p:.0f}" for p in pads))
        if left < -tol or right > vb_w + tol or top < -tol or bottom > vb_h + tol:
            bad += 1
            print(f"  [CANVAS] '{content[:46]}' ink=({left:.0f},{top:.0f})-({right:.0f},{bottom:.0f})")
    print(f"  result: {'FAIL' if bad else 'pass'} ({bad} issue(s))")
    return bad


def main():
    tol = float(sys.argv[1]) if len(sys.argv) > 1 else 1.0
    files = sys.argv[2:]
    if not files:
        print(__doc__)
        return 2
    return 1 if sum(audit(p, tol) for p in files) else 0


if __name__ == "__main__":
    sys.exit(main())
