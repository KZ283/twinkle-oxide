"""Make ui/img/intro-video.mp4: how to move the tray icon from the hidden icons to the taskbar.

All drawing is our own (no screenshots). Run from the repository root:
    python tools/intro/make_intro.py
Needs Pillow and ffmpeg on PATH. The icon comes from src-tauri/assets/tray-icons/dark/icon.ico.
"""
import subprocess
from pathlib import Path
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parents[2]
W, H, FPS, SECONDS = 800, 600, 30, 9
BAR_H = 72
BAR_Y = H - BAR_H
ICON = 36

DESK_TOP, DESK_BOTTOM = (22, 30, 44), (40, 52, 74)
BAR = (32, 32, 32)
FLY = (44, 44, 44)
HOVER = (62, 62, 62)
FG = (235, 235, 235)

# Fixed places
CHEVRON = (470, BAR_Y + BAR_H // 2)
SLOT = (530, BAR_Y + BAR_H // 2)          # where the icon lands on the taskbar
OTHERS = [(590, "wifi"), (650, "vol")]
FLY_BOX = (380, BAR_Y - 150, 560, BAR_Y - 14)
GRID = [(410 + c * 60, BAR_Y - 120 + r * 60) for r in range(2) for c in range(3)]
SPARK_CELL = GRID[4]

ico = Image.open(ROOT / "src-tauri/assets/tray-icons/dark/icon.ico")
ico.size = (64, 64)
SPARK = ico.copy().convert("RGBA").resize((ICON, ICON), Image.LANCZOS)


def ease(t):
    t = max(0.0, min(1.0, t))
    return 1 - (1 - t) ** 3


def lerp(a, b, t):
    return (a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t)


def background():
    img = Image.new("RGB", (W, H))
    d = ImageDraw.Draw(img)
    for y in range(BAR_Y):
        t = y / BAR_Y
        d.line([(0, y), (W, y)], fill=tuple(round(a + (b - a) * t) for a, b in zip(DESK_TOP, DESK_BOTTOM)))
    d.rectangle((0, BAR_Y, W, H), fill=BAR)
    d.line([(0, BAR_Y), (W, BAR_Y)], fill=(58, 58, 58))
    # system icons: wifi arcs and a speaker
    x, y = OTHERS[0][0], SLOT[1]
    for r in (6, 11, 16):
        d.arc((x - r, y - r + 6, x + r, y + r + 6), 225, 315, fill=FG, width=3)
    x = OTHERS[1][0]
    d.polygon([(x - 12, y - 5), (x - 6, y - 5), (x + 2, y - 12), (x + 2, y + 12), (x - 6, y + 5), (x - 12, y + 5)], fill=FG)
    d.arc((x - 4, y - 9, x + 12, y + 9), 300, 60, fill=FG, width=3)
    # clock as two bars (no text, so the video needs no font)
    d.rounded_rectangle((700, y - 12, 770, y - 4), 3, fill=FG)
    d.rounded_rectangle((706, y + 4, 764, y + 10), 3, fill=(170, 170, 170))
    return img


def chevron(d, open_):
    x, y = CHEVRON
    s = 8 if not open_ else -8
    d.line([(x - 9, y + s / 2), (x, y - s / 2), (x + 9, y + s / 2)], fill=FG, width=3, joint="curve")


def flyout(img, show_spark):
    d = ImageDraw.Draw(img)
    d.rounded_rectangle(FLY_BOX, 10, fill=FLY, outline=(70, 70, 70))
    shades = [(96, 140, 220), (120, 190, 120), (200, 120, 160), (180, 180, 180), None, (220, 180, 90)]
    for (cx, cy), col in zip(GRID, shades):
        if col:
            d.rounded_rectangle((cx - 12, cy - 12, cx + 12, cy + 12), 5, fill=col)
    if show_spark:
        img.paste(SPARK, (SPARK_CELL[0] - ICON // 2, SPARK_CELL[1] - ICON // 2), SPARK)


def cursor(d, pos, pressed):
    x, y = pos
    pts = [(0, 0), (0, 26), (7, 20), (12, 31), (17, 29), (12, 18), (21, 18)]
    sc = 0.92 if pressed else 1.0
    pts = [(x + px * sc, y + py * sc) for px, py in pts]
    d.polygon(pts, fill=(255, 255, 255), outline=(0, 0, 0), width=2)


# Timeline in seconds
REST = (300, 250)
def frame(t):
    img = background()
    d = ImageDraw.Draw(img)
    fly_open = 1.4 <= t < 4.6
    landed = t >= 4.4
    dragging = 2.6 <= t < 4.4
    if fly_open:
        flyout(img, show_spark=t < 2.6)
        d = ImageDraw.Draw(img)
    chevron(d, fly_open)
    hover_slot = t >= 5.6
    if hover_slot:
        d.rounded_rectangle((SLOT[0] - 26, SLOT[1] - 26, SLOT[0] + 26, SLOT[1] + 26), 6, fill=HOVER)
    if landed:
        img.paste(SPARK, (SLOT[0] - ICON // 2, SLOT[1] - ICON // 2), SPARK)

    # cursor path
    if t < 1.2:
        pos = lerp(REST, CHEVRON, ease((t - 0.3) / 0.9))
    elif t < 2.4:
        pos = lerp(CHEVRON, SPARK_CELL, ease((t - 1.6) / 0.8))
    elif t < 4.4:
        pos = lerp(SPARK_CELL, SLOT, ease((t - 2.8) / 1.4))
    elif t < 7.5:
        pos = SLOT
    else:
        pos = lerp(SLOT, REST, ease((t - 7.5) / 1.2))
    pressed = 1.2 <= t < 1.4 or dragging or 5.6 <= t < 5.8
    if dragging:
        ghost = SPARK.copy()
        img.paste(ghost, (int(pos[0] - ICON // 2), int(pos[1] - ICON // 2)), ghost)
    cursor(ImageDraw.Draw(img), (pos[0] + 4, pos[1] + 4), pressed)
    return img


def main():
    out = ROOT / "ui/img/intro-video.mp4"
    cmd = ["ffmpeg", "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{W}x{H}",
           "-r", str(FPS), "-i", "-", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "28",
           "-preset", "veryslow", "-tune", "animation", "-movflags", "+faststart", "-an", str(out)]
    p = subprocess.Popen(cmd, stdin=subprocess.PIPE)
    for i in range(FPS * SECONDS):
        p.stdin.write(frame(i / FPS).tobytes())
    p.stdin.close()
    if p.wait() != 0:
        raise SystemExit("ffmpeg failed")


if __name__ == "__main__":
    main()
