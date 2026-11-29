"""Generates the Scribble logo (SVG + PNGs + ICO). Run: python make_logo.py"""
import math
from PIL import Image, ImageDraw

S = 1024
def curve(n=3000):
    pts = []
    for i in range(n + 1):
        t = i / n
        phi = 2 * math.pi * 2.75 * t
        env = (math.sin(math.pi * t) ** 0.9) * 230 + 10
        x = 150 + 724 * t + 120 * math.cos(phi) * math.sin(math.pi * t) ** 0.6
        y = 520 + env * math.sin(phi)
        pts.append((x, y))
    return pts

pts = curve()
STROKE = 44
BG_TOP, BG_BOT = (46, 27, 99), (22, 14, 58)
INK = (255, 196, 84)

def render(size):
    k = 4
    big = S * k
    img = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    # gradient background in a rounded square
    grad = Image.new("RGBA", (big, big))
    gd = ImageDraw.Draw(grad)
    for y in range(big):
        f = y / big
        c = tuple(int(BG_TOP[j] + (BG_BOT[j] - BG_TOP[j]) * f) for j in range(3)) + (255,)
        gd.line([(0, y), (big, y)], fill=c)
    mask = Image.new("L", (big, big), 0)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, big - 1, big - 1], radius=230 * k, fill=255)
    img.paste(grad, (0, 0), mask)
    d = ImageDraw.Draw(img)
    p = [(x * k, y * k) for x, y in pts]
    r = STROKE * k / 2
    for x, y in p:
        d.ellipse([x - r, y - r, x + r, y + r], fill=INK + (255,))
    # red record dot at the tail end
    x, y = p[-1]
    rr = 46 * k
    d.ellipse([x - rr, y - rr, x + rr, y + rr], fill=(235, 52, 70, 255))
    return img.resize((size, size), Image.LANCZOS)

if __name__ == "__main__":
    import os
    here = os.path.dirname(os.path.abspath(__file__))
    render(512).save(os.path.join(here, "scribble-logo.png"))
    render(256).save(os.path.join(here, "scribble.ico"),
                     sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
    # raw RGBA icons for the window/taskbar and tray (idle and recording variants)
    def rec_variant(size):
        im = render(size)
        d = ImageDraw.Draw(im)
        r = size * 0.27
        cx, cy = size - r - size * 0.02, size - r - size * 0.02
        d.ellipse([cx - r - size * 0.04, cy - r - size * 0.04, cx + r + size * 0.04, cy + r + size * 0.04], fill=(255, 255, 255, 255))
        d.ellipse([cx - r, cy - r, cx + r, cy + r], fill=(235, 52, 70, 255))
        return im
    for name, size, fn in (("icon_idle", 64, render), ("icon_rec", 64, rec_variant), ("tray_idle", 32, render), ("tray_rec", 32, rec_variant)):
        open(os.path.join(here, name + ".rgba"), "wb").write(fn(size).convert("RGBA").tobytes())
    path = "M " + " L ".join(f"{x:.1f},{y:.1f}" for x, y in pts[::6])
    ex, ey = pts[-1]
    svg = f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" width="512" height="512">
<defs><linearGradient id="g" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="rgb{BG_TOP}"/><stop offset="1" stop-color="rgb{BG_BOT}"/></linearGradient></defs>
<rect width="1024" height="1024" rx="230" fill="url(#g)"/>
<path d="{path}" fill="none" stroke="rgb{INK}" stroke-width="{STROKE}" stroke-linecap="round" stroke-linejoin="round"/>
<circle cx="{ex:.1f}" cy="{ey:.1f}" r="46" fill="rgb(235,52,70)"/>
</svg>'''
    open(os.path.join(here, "scribble-logo.svg"), "w").write(svg)
    print("ok")


