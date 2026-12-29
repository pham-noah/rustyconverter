"""Draws RustyConverter's icon from one set of shapes and writes the files the project uses:

    assets/rustyconverter-256.png   the icon the add-on list shows
    assets/rustyconverter.ico       what the exe embeds (16 ... 256 px)
    tools/icon-proof.png            a strip of the same icon at 256, 64, 48, 32, 24 and 16 px, for tuning

Run from the repository root: python tools/make_icon.py

The mark is the teal tile (top #5EEAD4 washed down to #0F9E8C) with two white arrows stacked like
the swap sign: the top one points right, the bottom one points left, the file goes in and comes
out as another format. All geometry is written in a 512-unit tile; each size is drawn at 4x and
reduced with LANCZOS.
"""

from __future__ import annotations

from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"

TOP = (94, 234, 212)     # #5EEAD4
BOTTOM = (15, 158, 140)  # #0F9E8C
WHITE = (255, 255, 255, 255)
SS = 4                    # supersampling factor on top of the target side


def gradient(side: int) -> Image.Image:
    col = Image.new("RGB", (1, side))
    for y in range(side):
        t = y / max(1, side - 1)
        col.putpixel((0, y), tuple(round(a + (b - a) * t) for a, b in zip(TOP, BOTTOM)))
    return col.resize((side, side))


def tile(side: int) -> Image.Image:
    mask = Image.new("L", (side, side), 0)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, side - 1, side - 1], radius=round(116 * side / 512), fill=255)
    img = gradient(side)
    img.putalpha(mask)
    return img


def draw(side: int = 512) -> Image.Image:
    """The icon at `side` px: the tile and the two arrows of the swap sign."""
    s = side * SS
    k = s / 512.0
    icon = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    icon.alpha_composite(tile(s))
    d = ImageDraw.Draw(icon)
    # top arrow, pointing right
    d.rounded_rectangle([118 * k, 172 * k, 344 * k, 226 * k], radius=27 * k, fill=WHITE)
    d.polygon([(326 * k, 134 * k), (326 * k, 264 * k), (410 * k, 199 * k)], fill=WHITE)
    # bottom arrow, pointing left
    d.rounded_rectangle([168 * k, 286 * k, 394 * k, 340 * k], radius=27 * k, fill=WHITE)
    d.polygon([(186 * k, 248 * k), (186 * k, 378 * k), (102 * k, 313 * k)], fill=WHITE)
    return icon.resize((side, side), Image.Resampling.LANCZOS)


def main() -> None:
    ASSETS.mkdir(exist_ok=True)
    icon = draw(1024)
    png = icon.resize((256, 256), Image.Resampling.LANCZOS)
    png.save(ASSETS / "rustyconverter-256.png", optimize=True)
    ico_sizes = [(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)]
    png.save(ASSETS / "rustyconverter.ico", sizes=ico_sizes)
    proof = Image.new("RGBA", (256 + 64 + 48 + 32 + 24 + 16 + 60, 266), (30, 30, 30, 255))
    x = 5
    for size in (256, 64, 48, 32, 24, 16):
        im = png.resize((size, size), Image.Resampling.LANCZOS)
        proof.paste(im, (x, 5), im)
        x += size + 10
    proof.save(ROOT / "tools" / "icon-proof.png")
    print("wrote", ASSETS / "rustyconverter-256.png", "and", ASSETS / "rustyconverter.ico")


if __name__ == "__main__":
    main()
