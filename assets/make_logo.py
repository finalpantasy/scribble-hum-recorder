"""Generates the Scribble logo: a fractal tree of music notes. One big note (the hum) branches
at the top of its stem into two smaller notes, and each of those branches again, so one hummed
idea grows into a whole tune. Run: python make_logo.py. Writes scribble-logo.png/.svg,
scribble.ico and the raw RGBA window/tray icons."""
import math, os
from PIL import Image, ImageDraw

S = 1024
TOP, BOTTOM = (255, 138, 61), (226, 46, 102)  # warm orange to raspberry
INK = (255, 255, 255)
RADIUS = 230

# one note in its own units: head is an ellipse 2 wide, stem rises from its right side
HEAD_A, HEAD_B, TILT = 1.0, 0.72, -0.42
STEM_X, STEM_Y0, STEM_LEN, STEM_W = 0.86, -0.25, 3.7, 0.5
SPREAD, SHRINK = math.radians(32), 0.62   # branch angle each side, size of each child
ROOT_LEAN = math.radians(6)

def rot(p, a):
    c, s = math.cos(a), math.sin(a)
    return (p[0] * c - p[1] * s, p[0] * s + p[1] * c)

def head_poly(cx, cy, sc, ang):
    P = lambda p: (cx + rot(p, ang)[0] * sc, cy + rot(p, ang)[1] * sc)
    return [P((HEAD_A * math.cos(u) * math.cos(TILT) - HEAD_B * math.sin(u) * math.sin(TILT),
               HEAD_A * math.cos(u) * math.sin(TILT) + HEAD_B * math.sin(u) * math.cos(TILT)))
            for u in (2 * math.pi * k / 64 for k in range(64))]

def shapes(depth):
    """Heads (polygons) and lines (points, width) for the whole tree, in unfitted units.
    Every branch point carries one note head; from it two thinner stems grow, each ending
    in a smaller head, down to the outermost notes, which get flags."""
    heads, lines = [], []
    def node(cx, cy, sc, ang, d):
        heads.append(head_poly(cx, cy, sc, ang))
        base = rot((STEM_X, STEM_Y0), ang)
        bx, by = cx + base[0] * sc, cy + base[1] * sc
        if d == 0:
            tip = rot((0, -STEM_LEN), ang)
            tx, ty = bx + tip[0] * sc, by + tip[1] * sc
            lines.append(([(bx, by), (tx, ty)], STEM_W * sc))
            flag = [rot((1.0 * math.sin(t * math.pi * 0.85), 2.4 * t - 0.3 * math.sin(t * math.pi)), ang) for t in (i / 24 for i in range(25))]
            lines.append(([(tx + f[0] * sc, ty + f[1] * sc) for f in flag], STEM_W * sc))
            return
        for side in (-1, 1):
            a = ang + side * SPREAD
            tip = rot((0, -STEM_LEN), a)
            tx, ty = bx + tip[0] * sc, by + tip[1] * sc
            lines.append(([(bx, by), (tx, ty)], STEM_W * sc))
            c = sc * SHRINK
            back = rot((STEM_X, STEM_Y0), a)  # put the child's stem foot on this tip
            node(tx - back[0] * c, ty - back[1] * c, c, a, d - 1)
    node(0.0, 0.0, 1.0, ROOT_LEAN, depth)
    # fit inside the tile with a margin
    xs = [x for h in heads for x, _ in h] + [x for l, w in lines for x, _ in l]
    ys = [y for h in heads for _, y in h] + [y for l, w in lines for _, y in l]
    x0, x1, y0, y1 = min(xs), max(xs), min(ys), max(ys)
    m = 150.0
    k = min((S - 2 * m) / (x1 - x0), (S - 2 * m) / (y1 - y0))
    ox, oy = (S - (x1 - x0) * k) / 2 - x0 * k, (S - (y1 - y0) * k) / 2 - y0 * k
    F = lambda pts: [(ox + x * k, oy + y * k) for x, y in pts]
    return [F(h) for h in heads], [(F(l), w * k) for l, w in lines]

def stroke(d, pts, w, col):
    """Thick pen line with round ends and joins (stamped discs, no seams)."""
    r = w / 2
    for (x0, y0), (x1, y1) in zip(pts, pts[1:]):
        n = max(1, int(math.hypot(x1 - x0, y1 - y0) / max(r * 0.25, 0.5)))
        for i in range(n + 1):
            x, y = x0 + (x1 - x0) * i / n, y0 + (y1 - y0) * i / n
            d.ellipse((x - r, y - r, x + r, y + r), fill=col)

def tile(big):
    """Rounded square with a top-to-bottom gradient."""
    grad = Image.new("RGBA", (1, big))
    for y in range(big):
        f = y / (big - 1)
        grad.putpixel((0, y), tuple(int(TOP[i] + (BOTTOM[i] - TOP[i]) * f) for i in range(3)) + (255,))
    grad = grad.resize((big, big))
    mask = Image.new("L", (big, big), 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, big - 1, big - 1), radius=RADIUS * big / S, fill=255)
    out = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    out.paste(grad, (0, 0), mask)
    return out

def depth_for(size):
    return 3 if size >= 64 else 2 if size >= 32 else 1

def render(size, bold=1.0):
    k = (4 if size >= 256 else 16) * size / S
    big = int(S * k)
    img = tile(big)
    d = ImageDraw.Draw(img)
    s = lambda pts: [(x * k, y * k) for x, y in pts]
    heads, lines = shapes(depth_for(size))
    for pts, w in lines:
        stroke(d, s(pts), w * bold * k, INK)
    for h in heads:
        d.polygon(s(h), fill=INK)
    return img.resize((size, size), Image.LANCZOS)

def svg():
    path = lambda pts: "M" + " L".join("%.1f %.1f" % p for p in pts)
    body = ""
    heads, lines = shapes(3)
    for line, w in lines:
        body += '<path d="%s" fill="none" stroke="#fff" stroke-width="%.1f" stroke-linecap="round" stroke-linejoin="round"/>' % (path(line), w)
    for h in heads:
        body += '<polygon points="%s" fill="#fff"/>' % " ".join("%.1f,%.1f" % p for p in h)
    return ('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" width="512" height="512">'
            '<defs><linearGradient id="g" x1="0" y1="0" x2="0" y2="1">'
            '<stop offset="0" stop-color="rgb%s"/><stop offset="1" stop-color="rgb%s"/></linearGradient></defs>'
            '<rect width="1024" height="1024" rx="%d" fill="url(#g)"/>%s</svg>' % (TOP, BOTTOM, RADIUS, body))


if __name__ == "__main__":
    here = os.path.dirname(os.path.abspath(__file__))
    render(512).save(os.path.join(here, "scribble-logo.png"))
    # small sizes get a bolder line so it still reads at 16 px
    ico = [render(s, 1.0 if s >= 48 else 1.5) for s in (256, 48, 32, 24, 16)]
    ico[0].save(os.path.join(here, "scribble.ico"), sizes=[(s, s) for s in (16, 24, 32, 48, 256)], append_images=ico[1:])
    # recording variants (red badge) are drawn at runtime by the app
    for name, size, bold in (("icon_idle", 64, 1.0), ("tray_idle", 32, 1.5)):
        open(os.path.join(here, name + ".rgba"), "wb").write(render(size, bold).convert("RGBA").tobytes())
    open(os.path.join(here, "scribble-logo.svg"), "w").write(svg())
    # preview strip for review: 512, 64, 32, 16 on light and dark
    strip = Image.new("RGBA", (512 + 64 + 32 + 16 + 80, 1024), (0, 0, 0, 0))
    for row, bg in enumerate(((243, 243, 243, 255), (32, 32, 32, 255))):
        y0 = row * 512
        strip.paste(Image.new("RGBA", (strip.width, 512), bg), (0, y0))
        x = 0
        for s in (512, 64, 32, 16):
            im = render(s, 1.0 if s >= 48 else 1.5)
            strip.alpha_composite(im, (x, y0 + (512 - s) // 2))
            x += s + 20
    strip.save(os.path.join(here, "..", "target", "logo-preview.png"))
    print("ok")
