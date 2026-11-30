"""Generates the Scribble logo: a hummed sound wave, drawn as one pen line, that ends in a
music note. It says what the app does: you hum, it writes the notes down.
Run: python make_logo.py. Writes scribble-logo.png/.svg, scribble.ico and the raw RGBA
window/tray icons."""
import math, os
from PIL import Image, ImageDraw

S = 1024
TOP, BOTTOM = (255, 138, 61), (226, 46, 102)  # warm orange to raspberry
INK = (255, 255, 255)
RADIUS = 230
STROKE = 74

def wave():
    """Pen path: a wave that starts small, grows louder, then dips into the note head."""
    pts = []
    x0, x1, y = 175.0, 555.0, 560.0
    n = 400
    for i in range(n + 1):
        t = i / n
        amp = 30 + 120 * t
        x = x0 + (x1 - x0) * t
        pts.append((x, y - amp * math.sin(t * 2.25 * 2 * math.pi)))
    # ease from the last crest down into the left side of the note head
    ex, ey = pts[-1]
    hx, hy = 625.0, 715.0
    for i in range(1, 41):
        t = i / 40
        pts.append((ex + (hx - ex) * t, ey + (hy - ey) * (t * t * (3 - 2 * t))))
    return pts

HEAD = (690.0, 725.0, 108.0, 76.0, -0.42)  # center x, y, half width, half height, tilt
STEM_X = 690.0 + 108.0 * math.cos(-0.42) - 14
STEM = [(STEM_X, 690.0), (STEM_X, 270.0)]

def flag():
    pts = []
    for i in range(41):
        t = i / 40
        # S-shaped flag: out to the right, then curling back down
        x = STEM_X + 95 * math.sin(t * math.pi * 0.85)
        y = 270.0 + 250 * t - 30 * math.sin(t * math.pi)
        pts.append((x, y))
    return pts

def ellipse(cx, cy, a, b, tilt, n=72):
    c, s = math.cos(tilt), math.sin(tilt)
    return [(cx + a * math.cos(u) * c - b * math.sin(u) * s, cy + a * math.cos(u) * s + b * math.sin(u) * c)
            for u in (2 * math.pi * k / n for k in range(n))]

def stroke(d, pts, w, col, k):
    """Thick pen line with round ends and joins."""
    r = w * k / 2
    p = [(x * k, y * k) for x, y in pts]
    # stamp discs every ~quarter radius: no seams at the joins
    for (x0, y0), (x1, y1) in zip(p, p[1:]):
        n = max(1, int(math.hypot(x1 - x0, y1 - y0) / (r * 0.25)))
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

def render(size, bold=1.0):
    k = (4 if size >= 256 else 16) * size / S
    big = int(S * k)
    img = tile(big)
    d = ImageDraw.Draw(img)
    w = STROKE * bold
    stroke(d, wave(), w, INK, k)
    stroke(d, STEM, w * 0.8, INK, k)
    stroke(d, flag(), w * 0.8, INK, k)
    d.polygon([(x * k, y * k) for x, y in ellipse(*HEAD)], fill=INK)
    return img.resize((size, size), Image.LANCZOS)

def svg():
    def path(pts): return "M" + " L".join("%.1f %.1f" % p for p in pts)
    lines = [(wave(), STROKE), (STEM, STROKE * 0.8), (flag(), STROKE * 0.8)]
    body = "".join('<path d="%s" fill="none" stroke="#fff" stroke-width="%.0f" stroke-linecap="round" stroke-linejoin="round"/>'
                   % (path(p), w) for p, w in lines)
    head = '<polygon points="%s" fill="#fff"/>' % " ".join("%.1f,%.1f" % p for p in ellipse(*HEAD))
    return ('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" width="512" height="512">'
            '<defs><linearGradient id="g" x1="0" y1="0" x2="0" y2="1">'
            '<stop offset="0" stop-color="rgb%s"/><stop offset="1" stop-color="rgb%s"/></linearGradient></defs>'
            '<rect width="1024" height="1024" rx="%d" fill="url(#g)"/>%s%s</svg>' % (TOP, BOTTOM, RADIUS, body, head))


if __name__ == "__main__":
    here = os.path.dirname(os.path.abspath(__file__))
    render(512).save(os.path.join(here, "scribble-logo.png"))
    # small sizes get a bolder line so it still reads at 16 px
    ico = [render(s, 1.0 if s >= 48 else 1.35) for s in (256, 48, 32, 24, 16)]
    ico[0].save(os.path.join(here, "scribble.ico"), sizes=[(s, s) for s in (16, 24, 32, 48, 256)], append_images=ico[1:])
    # recording variants (red badge) are drawn at runtime by the app
    for name, size, bold in (("icon_idle", 64, 1.0), ("tray_idle", 32, 1.35)):
        open(os.path.join(here, name + ".rgba"), "wb").write(render(size, bold).convert("RGBA").tobytes())
    open(os.path.join(here, "scribble-logo.svg"), "w").write(svg())
    # preview strip for review: 512, 64, 32, 16 on light and dark
    strip = Image.new("RGBA", (512 + 64 + 32 + 16 + 80, 1024), (0, 0, 0, 0))
    for row, bg in enumerate(((243, 243, 243, 255), (32, 32, 32, 255))):
        y0 = row * 512
        strip.paste(Image.new("RGBA", (strip.width, 512), bg), (0, y0))
        x = 0
        for s in (512, 64, 32, 16):
            im = render(s, 1.0 if s >= 48 else 1.35)
            strip.alpha_composite(im, (x, y0 + (512 - s) // 2))
            x += s + 20
    strip.save(os.path.join(here, "..", "target", "logo-preview.png"))
    print("ok")
