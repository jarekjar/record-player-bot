"""Draws icon.ico, a small record. Needs Pillow."""

from pathlib import Path

from PIL import Image, ImageDraw

S = 1024
img = Image.new("RGBA", (S, S))
d = ImageDraw.Draw(img)


def ring(r, **kw):
    d.ellipse((S / 2 - r, S / 2 - r, S / 2 + r, S / 2 + r), **kw)


ring(500, fill="#17181c", outline="#5c626d", width=14)
for r in (430, 370, 310):
    ring(r, outline="#34373e", width=10)
ring(215, fill="#62c4f5")
ring(45, fill="#17181c")
img.resize((256, 256), Image.LANCZOS).save(
    Path(__file__).with_name("icon.ico"), sizes=[(n, n) for n in (16, 24, 32, 48, 64, 128, 256)])
