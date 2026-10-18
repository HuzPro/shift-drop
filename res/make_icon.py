"""Regenerate res/shiftdrop.ico: python res/make_icon.py"""
import math
from pathlib import Path

from PIL import Image, ImageDraw

S = 1024
PETALS = 6


def petal_mask(i, r_in, r_out, gap_px, rnd):
    """Annular sector with a constant pixel gap and corners rounded by `rnd` (Minkowski sum with a disc)."""
    m = Image.new("L", (S, S), 0)
    d = ImageDraw.Draw(m)
    span = math.radians(360 / PETALS)
    mid = i * span - math.pi / 2
    ri, ro = r_in + rnd, r_out - rnd

    def edge(r):  # half-angle that keeps the straight edges gap/2 + rnd away from the centre line
        return span / 2 - math.asin((gap_px / 2 + rnd) / r)

    pts = []
    for k in range(97):
        a = mid - edge(ro) + 2 * edge(ro) * k / 96
        pts.append((S / 2 + ro * math.cos(a), S / 2 + ro * math.sin(a)))
    for k in range(97):
        a = mid + edge(ri) - 2 * edge(ri) * k / 96
        pts.append((S / 2 + ri * math.cos(a), S / 2 + ri * math.sin(a)))
    d.polygon(pts, fill=255)
    for (x0, y0), (x1, y1) in zip(pts, pts[1:] + pts[:1]):
        for t in range(9):
            x, y = x0 + (x1 - x0) * t / 8, y0 + (y1 - y0) * t / 8
            d.ellipse((x - rnd, y - rnd, x + rnd, y + rnd), fill=255)
    return m


def render():
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    colors = [(0xFF, 0x6A, 0x2B)] + [(0xFF, 0xB5, 0x85)] * (PETALS - 1)
    for i in range(PETALS):
        layer = Image.new("RGBA", (S, S), colors[i] + (255,))
        img.paste(layer, (0, 0), petal_mask(i, S * 0.215, S * 0.49, S * 0.035, S * 0.05))
    d = ImageDraw.Draw(img)
    r = S * 0.165
    d.ellipse((S / 2 - r, S / 2 - r, S / 2 + r, S / 2 + r), fill=(0xFF, 0xF4, 0xEC, 255))
    return img


def main():
    big = render()
    sizes = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]
    frames = [big.resize((s, s), Image.LANCZOS) for s in sizes]
    out = Path(__file__).with_name("shiftdrop.ico")
    frames[-1].save(out, sizes=[(s, s) for s in sizes], append_images=frames[:-1])
    big.resize((512, 512), Image.LANCZOS).save(out.with_name("shiftdrop-512.png"))
    print("wrote", out)


if __name__ == "__main__":
    main()


def wizard_art():
    """Installer side and corner images, light and dark, at 100/150/200% scale."""
    from PIL import ImageFilter
    out = Path(__file__).parent / "installer"
    out.mkdir(exist_ok=True)
    wheel = render()
    for dark in (False, True):
        top, bottom = ((0x2A, 0x24, 0x22), (0x14, 0x12, 0x14)) if dark else ((0xFF, 0xFD, 0xFA), (0xFF, 0xEE, 0xE3))
        for pct in (100, 150, 200):
            w, h = 164 * pct // 100, 314 * pct // 100
            img = Image.new("RGB", (w, h))
            d = ImageDraw.Draw(img)
            for y in range(h):
                t = y / (h - 1)
                d.line([(0, y), (w, y)], fill=tuple(round(a + (b - a) * t) for a, b in zip(top, bottom)))
            glow = Image.new("RGBA", (w, h), (0, 0, 0, 0))
            gd = ImageDraw.Draw(glow)
            r = w * 0.62
            gd.ellipse((w / 2 - r, h * 0.42 - r, w / 2 + r, h * 0.42 + r), fill=(0xFF, 0x8A, 0x4C, 70 if dark else 38))
            glow = glow.filter(ImageFilter.GaussianBlur(w * 0.18))
            img.paste(glow, (0, 0), glow)
            s = int(w * 0.62)
            wh = wheel.resize((s, s), Image.LANCZOS)
            img.paste(wh, ((w - s) // 2, int(h * 0.42 - s / 2)), wh)
            suffix = "-dark" if dark else ""
            img.save(out / f"wizard{suffix}-{pct}.bmp")
            sm = 55 * pct // 100
            small = Image.new("RGB", (sm, sm), (0x20, 0x20, 0x20) if dark else (0xFF, 0xFF, 0xFF))
            ws = wheel.resize((int(sm * 0.86), int(sm * 0.86)), Image.LANCZOS)
            small.paste(ws, ((sm - ws.width) // 2, (sm - ws.height) // 2), ws)
            small.save(out / f"small{suffix}-{pct}.bmp")
    print("wrote", out)


if __name__ == "__main__":
    wizard_art()
