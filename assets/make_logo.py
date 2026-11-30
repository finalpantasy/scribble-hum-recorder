"""Generates the Scribble logo: a faceted (low-poly, crystal-cut) music note. The head is a cut
gem, the stem a beveled bar, and the flag a folded zigzag ribbon: the hummed sound wave turning
into the note. Facets are lit from the top left in warm orange to raspberry.
Run: python make_logo.py. Writes scribble-logo.png/.svg, scribble.ico and the raw RGBA
window/tray icons."""
import math, os
from PIL import Image, ImageDraw

S = 1024
DARK, LIGHT = (122, 18, 64), (255, 196, 120)   # deepest raspberry to bright peach
LIGHT_DIR = (-0.62, -0.78)                      # light from the top left

def shade(f):
    f = max(0.0, min(1.0, f))
    return tuple(int(DARK[i] + (LIGHT[i] - DARK[i]) * f) for i in range(3))

def facets():
    """List of (triangle, brightness 0..1)."""
    out = []
    # --- head: a gem on a tilted ellipse, fanned from a peak set toward the light
    cx, cy, rx, ry, tilt = 400.0, 735.0, 165.0, 118.0, -0.42
    c, s_ = math.cos(tilt), math.sin(tilt)
    E = lambda u, f: (cx + rx * f * math.cos(u) * c - ry * f * math.sin(u) * s_, cy + rx * f * math.cos(u) * s_ + ry * f * math.sin(u) * c)
    outer = [E(2 * math.pi * (k + 0.5) / 10, 1.0) for k in range(10)]
    inner = [E(2 * math.pi * (2 * k + 1.5) / 10, 0.55) for k in range(5)]
    peak = (cx - 45, cy - 32)
    def f_of(tri):
        mx = sum(p[0] for p in tri) / 3 - cx; my = sum(p[1] for p in tri) / 3 - cy
        n = math.hypot(mx, my) or 1
        return 0.5 + 0.48 * (mx / n * LIGHT_DIR[0] + my / n * LIGHT_DIR[1])
    for k in range(5):
        i0, i1 = inner[k], inner[(k + 1) % 5]
        o0, o1, o2 = outer[2 * k + 1], outer[(2 * k + 2) % 10], outer[(2 * k + 3) % 10]
        # crown: inner ring to the peak, a touch brighter
        tri = [peak, i0, i1]; out.append((tri, f_of(tri) + 0.08))
        # pavilion: outer ring facets, alternately folded toward and away from the light
        for tri, bump in (([i0, o0, o1], 0.0), ([i0, o1, i1], -0.08), ([i1, o1, o2], 0.04)):
            out.append((tri, f_of(tri) + bump))
    # --- stem: a beveled bar, lit face on the left, shadow face on the right, cut in steps
    x0, x1, xm = 512.0, 592.0, 552.0
    top, bottom = 170.0, 712.0
    cuts = [bottom, 560.0, 410.0, 270.0, top]
    for i in range(len(cuts) - 1):
        ya, yb = cuts[i], cuts[i + 1]
        step = 0.04 * i
        out.append(([(x0, ya), (xm, ya), (xm, yb)], 0.78 + step))
        out.append(([(x0, ya), (xm, yb), (x0, yb)], 0.70 + step))
        out.append(([(xm, ya), (x1, ya), (x1, yb)], 0.30 + step))
        out.append(([(xm, ya), (x1, yb), (xm, yb)], 0.38 + step))
    # --- flag: a folded zigzag ribbon (the sound wave), each fold a light and a dark face
    spine = [(560, 175), (710, 260), (650, 360), (800, 450), (735, 555), (815, 625)]
    width = 96.0
    edges = []
    for i, (x, y) in enumerate(spine):
        a = spine[max(i - 1, 0)]; b = spine[min(i + 1, len(spine) - 1)]
        dx, dy = b[0] - a[0], b[1] - a[1]
        n = math.hypot(dx, dy) or 1
        w = width * (1 - 0.45 * i / (len(spine) - 1))   # ribbon tapers toward its end
        edges.append(((x - dy / n * w / 2, y + dx / n * w / 2), (x + dy / n * w / 2, y - dx / n * w / 2)))
    for i in range(len(spine) - 1):
        (l0, r0), (l1, r1) = edges[i], edges[i + 1]
        up = i % 2 == 0
        out.append(([l0, r0, r1], 0.92 - 0.06 * i if up else 0.22 + 0.04 * i))
        out.append(([l0, r1, l1], 0.80 - 0.06 * i if up else 0.34 + 0.04 * i))
    # fit the whole mark inside the canvas with a small margin
    xs = [p[0] for t, _ in out for p in t]; ys = [p[1] for t, _ in out for p in t]
    m = 60.0
    k = min((S - 2 * m) / (max(xs) - min(xs)), (S - 2 * m) / (max(ys) - min(ys)))
    ox = (S - (max(xs) - min(xs)) * k) / 2 - min(xs) * k
    oy = (S - (max(ys) - min(ys)) * k) / 2 - min(ys) * k
    return [([(ox + x * k, oy + y * k) for x, y in t], f) for t, f in out]

def render(size):
    k = 4 if size >= 256 else 16
    big = size * k
    img = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    sc = big / S
    for tri, f in facets():
        pts = [(x * sc, y * sc) for x, y in tri]
        d.polygon(pts, fill=shade(f) + (255,))
        # a hairline in the same color closes the seams between facets
        d.line(pts + [pts[0]], fill=shade(f) + (255,), width=max(1, k // 2))
    return img.resize((size, size), Image.LANCZOS)

def svg():
    body = "".join('<polygon points="%s" fill="rgb%s" stroke="rgb%s" stroke-width="1" stroke-linejoin="round"/>'
                   % (" ".join("%.1f,%.1f" % p for p in tri), shade(f), shade(f)) for tri, f in facets())
    return '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" width="512" height="512">%s</svg>' % body


if __name__ == "__main__":
    here = os.path.dirname(os.path.abspath(__file__))
    render(512).save(os.path.join(here, "scribble-logo.png"))
    ico = [render(s) for s in (256, 48, 32, 24, 16)]
    ico[0].save(os.path.join(here, "scribble.ico"), sizes=[(s, s) for s in (16, 24, 32, 48, 256)], append_images=ico[1:])
    # recording variants (red badge) are drawn at runtime by the app
    for name, size in (("icon_idle", 64), ("tray_idle", 32)):
        open(os.path.join(here, name + ".rgba"), "wb").write(render(size).convert("RGBA").tobytes())
    open(os.path.join(here, "scribble-logo.svg"), "w").write(svg())
    # preview strip for review: 512, 64, 32, 16 on light and dark
    strip = Image.new("RGBA", (512 + 64 + 32 + 16 + 80, 1024), (0, 0, 0, 0))
    for row, bg in enumerate(((243, 243, 243, 255), (32, 32, 32, 255))):
        y0 = row * 512
        strip.paste(Image.new("RGBA", (strip.width, 512), bg), (0, y0))
        x = 0
        for s in (512, 64, 32, 16):
            strip.alpha_composite(render(s), (x, y0 + (512 - s) // 2))
            x += s + 20
    strip.save(os.path.join(here, "..", "target", "logo-preview.png"))
    print("ok")
