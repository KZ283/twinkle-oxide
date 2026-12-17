"""Make every Twinkle Oxide icon file from the sparkle drawing (see sparkle.svg).

Run from the repository root:  python tools/icon/make_icons.py
Needs Pillow. Each size is drawn on its own at 8x and scaled down, so small sizes stay sharp.
"""
from pathlib import Path
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parents[2]
SS = 8  # supersampling factor

# The sparkle in a 32x32 box: (start, [(c1, c2, end), ...]) cubic Bezier segments.
BIG = ((14, 4), [((14.9, 11.2), (17.8, 14.1), (25, 15)), ((17.8, 15.9), (14.9, 18.8), (14, 26)),
                 ((13.1, 18.8), (10.2, 15.9), (3, 15)), ((10.2, 14.1), (13.1, 11.2), (14, 4))])
SMALL = ((25, 3.5), [((25.4, 6.1), (26.4, 7.1), (29, 7.5)), ((26.4, 7.9), (25.4, 8.9), (25, 11.5)),
                     ((24.6, 8.9), (23.6, 7.9), (21, 7.5)), ((23.6, 7.1), (24.6, 6.1), (25, 3.5))])
BOUNDS = (3, 3.5, 29, 26)  # x0, y0, x1, y1 of both stars
TILE = (0x1E, 0x1A, 0x17, 255)
GRAD = ((0xF5, 0x9A, 0x5C), (0xC6, 0x4F, 0x1C))


def bezier(p0, c1, c2, p1, n=24):
    for i in range(1, n + 1):
        t = i / n
        u = 1 - t
        yield (u**3 * p0[0] + 3 * u * u * t * c1[0] + 3 * u * t * t * c2[0] + t**3 * p1[0],
               u**3 * p0[1] + 3 * u * u * t * c1[1] + 3 * u * t * t * c2[1] + t**3 * p1[1])


def polygon(shape, fit, size):
    """Points of one star, with the two stars' box fitted into `fit` (fraction of the canvas)."""
    x0, y0, x1, y1 = BOUNDS
    scale = size * fit / max(x1 - x0, y1 - y0)
    ox = (size - (x1 - x0) * scale) / 2 - x0 * scale
    oy = (size - (y1 - y0) * scale) / 2 - y0 * scale
    start, segs = shape
    pts, cur = [start], start
    for c1, c2, end in segs:
        pts += list(bezier(cur, c1, c2, end))
        cur = end
    return [(x * scale + ox, y * scale + oy) for x, y in pts]


def glyph_mask(size, fit):
    s = size * SS
    m = Image.new("L", (s, s), 0)
    d = ImageDraw.Draw(m)
    for shape in (BIG, SMALL):
        d.polygon(polygon(shape, fit, s), fill=255)
    return m


def gradient(size):
    s = size * SS
    g = Image.new("RGBA", (s, s))
    px = g.load()
    for y in range(s):
        for x in range(s):
            t = (x + y) / (2 * (s - 1))
            px[x, y] = tuple(round(a + (b - a) * t) for a, b in zip(*GRAD)) + (255,)
    return g


def app_icon(size):
    """The rust sparkle on the dark rounded tile."""
    s = size * SS
    img = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    tile = Image.new("L", (s, s), 0)
    ImageDraw.Draw(tile).rounded_rectangle((0, 0, s - 1, s - 1), radius=s * 7 / 32, fill=255)
    img.paste(Image.new("RGBA", (s, s), TILE), (0, 0), tile)
    # Small sizes get a larger star, so its thin points stay visible.
    img.paste(gradient(size), (0, 0), glyph_mask(size, 0.62 if size >= 48 else 0.78))
    return img.resize((size, size), Image.LANCZOS)


def tray_glyph(size, rgb):
    """A one-colour sparkle that fills the canvas, as Windows tray icons do."""
    s = size * SS
    img = Image.new("RGBA", (s, s), rgb + (0,))
    img.paste(Image.new("RGBA", (s, s), rgb + (255,)), (0, 0), glyph_mask(size, 0.96))
    return img.resize((size, size), Image.LANCZOS)


def save_ico(path, frames):
    frames = sorted(frames, key=lambda f: f.size[0], reverse=True)
    frames[0].save(path, format="ICO", sizes=[f.size for f in frames], append_images=frames[1:])


def main():
    app_sizes = [16, 20, 24, 32, 40, 48, 64, 96, 128, 192, 256]
    save_ico(ROOT / "src-tauri/icons/icon.ico", [app_icon(n) for n in app_sizes])
    app_icon(512).save(ROOT / "src-tauri/icons/icon.png")
    app_icon(256).save(ROOT / "ui/img/logo.png")
    tray_sizes = [16, 20, 24, 32, 48, 64]
    # dark = dark taskbar (white glyph); light = light taskbar (black glyph)
    save_ico(ROOT / "src-tauri/assets/tray-icons/dark/icon.ico", [tray_glyph(n, (255, 255, 255)) for n in tray_sizes])
    save_ico(ROOT / "src-tauri/assets/tray-icons/light/icon.ico", [tray_glyph(n, (0, 0, 0)) for n in tray_sizes])
    tray_glyph(64, (255, 255, 255)).save(ROOT / "ui/img/icon@4x.png")
    app_icon(180).save(ROOT / "site/apple-touch-icon.png")


if __name__ == "__main__":
    main()
