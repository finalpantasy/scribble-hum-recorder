"""Generates the Scribble logo: a faceted bird whose wings are scissor blades.
Each blade's hole holds a smaller copy of the whole bird (a fractal). Run: python make_logo.py
Writes scribble-logo.png/.svg, scribble.ico and the raw RGBA window/tray icons."""
import math, os
from PIL import Image, ImageDraw

S = 1024

def rot(p, a):
    c, s = math.cos(a), math.sin(a)
    return (p[0] * c - p[1] * s, p[0] * s + p[1] * c)

def ring(d, n, length=1.0, half=0.28, base=0.0, hole=0.58):
    """Blade as a rhombus ring along unit direction d. Returns (outer, inner) vertex lists."""
    def pt(t, w): return (d[0] * t + n[0] * w, d[1] * t + n[1] * w)
    outer = [pt(base, 0), pt(length * 0.5, half), pt(length, 0), pt(length * 0.5, -half)]
    cx = pt(length * 0.55, 0)
    inner = [(cx[0] + (o[0] - cx[0]) * hole, cx[1] + (o[1] - cx[1]) * hole) for o in outer]
    # base vertex of the hole sits a little off the pivot so the ring keeps a body
    return outer, inner, cx

def teal(f, depth):
    """f in 0..1 brightness; deeper copies glow lighter."""
    lo, hi = (7, 84, 104), (150, 238, 244)
    f = max(0.0, min(1.0, f + 0.06 * depth))
    return tuple(int(lo[i] + (hi[i] - lo[i]) * f) for i in range(3))

def bird(polys, ox, oy, scale, ang, depth, max_depth):
    """Appends (points, rgb) faces for one bird to polys; recurses into the blade holes."""
    T = lambda p: (ox + rot((p[0] * scale, p[1] * scale), ang)[0], oy + rot((p[0] * scale, p[1] * scale), ang)[1])
    faces = []  # local-coordinate faces (points, brightness)
    holes = []
    for sgn in (-1, 1):
        a = math.radians(-90 + sgn * 38)
        d = (math.cos(a), math.sin(a)); n = (-d[1], d[0])
        outer, inner, cx = ring(d, n)
        for i in range(4):
            j = (i + 1) % 4
            quad = [outer[i], outer[j], inner[j], inner[i]]
            mid = ((outer[i][0] + outer[j][0]) / 2, (outer[i][1] + outer[j][1]) / 2)
            f = 0.5 + 0.5 * (mid[0] * -0.55 + mid[1] * -0.65) + (0.12 if i % 2 else -0.08)
            faces.append((quad, f))
        holes.append((cx, a))
    # body: kite from the pivot down to the tail, split into two shaded halves
    tail = (0.0, 0.62)
    faces.append(([(0, 0), (-0.13, 0.16), tail], 0.30))
    faces.append(([(0, 0), tail, (0.13, 0.16)], 0.62))
    # head and beak
    faces.append(([(0, 0), (-0.09, -0.2), (0.0, -0.46)], 0.78))
    faces.append(([(0, 0), (0.0, -0.46), (0.09, -0.2)], 0.50))
    faces.append(([(0.0, -0.46), (0.16, -0.38), (0.02, -0.34)], 0.92))
    for pts, f in faces:
        polys.append(([T(p) for p in pts], teal(f, depth)))
    if depth < max_depth:
        for (cx, a) in holes:
            c = T(cx)
            # child stands along the blade direction, so its own "up" follows the wing
            child_ang = ang + (a + math.pi / 2)
            bird(polys, c[0], c[1], scale * 0.30, child_ang, depth + 1, max_depth)

def mark(max_depth):
    polys = []
    scale = 600
    bird(polys, 512, 575, scale, 0.0, 0, max_depth)
    return polys

def render(size, max_depth=3):
    k = 4 if size >= 256 else 8
    big = size * k
    img = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    for pts, col in mark(max_depth):
        d.polygon([(x * big / S, y * big / S) for x, y in pts], fill=col + (255,))
    return img.resize((size, size), Image.LANCZOS)

def rec_variant(size, depth):
    im = render(size, depth)
    d = ImageDraw.Draw(im)
    r = size * 0.22
    cx, cy = size - r - size * 0.03, size - r - size * 0.03
    d.ellipse([cx - r - size * 0.04, cy - r - size * 0.04, cx + r + size * 0.04, cy + r + size * 0.04], fill=(255, 255, 255, 255))
    d.ellipse([cx - r, cy - r, cx + r, cy + r], fill=(235, 52, 70, 255))
    return im

if __name__ == "__main__":
    here = os.path.dirname(os.path.abspath(__file__))
    render(512).save(os.path.join(here, "scribble-logo.png"))
    render(256).save(os.path.join(here, "scribble.ico"),
                     sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
    for name, size, depth, fn in (("icon_idle", 64, 2, None), ("icon_rec", 64, 2, rec_variant),
                                  ("tray_idle", 32, 1, None), ("tray_rec", 32, 1, rec_variant)):
        im = fn(size, depth) if fn else render(size, depth)
        open(os.path.join(here, name + ".rgba"), "wb").write(im.convert("RGBA").tobytes())
    paths = "".join(
        '<polygon points="%s" fill="rgb%s"/>' % (" ".join("%.1f,%.1f" % p for p in pts), col)
        for pts, col in mark(3))
    open(os.path.join(here, "scribble-logo.svg"), "w").write(
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" width="512" height="512">%s</svg>' % paths)
    print("ok")
