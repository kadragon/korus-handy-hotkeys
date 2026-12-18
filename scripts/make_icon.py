"""Render assets/app.ico: a keycap with a lightning bolt on a blue tile.

Run with Pillow installed: python scripts/make_icon.py
"""

from pathlib import Path

from PIL import Image, ImageDraw

SIZES = (16, 20, 24, 32, 40, 48, 64, 128, 256)
SCALE = 8
OUTPUT = Path(__file__).resolve().parent.parent / "assets" / "app.ico"


def lerp(a, b, t):
    return tuple(round(x + (y - x) * t) for x, y in zip(a, b))


def render(size):
    canvas = size * SCALE
    unit = canvas / 256

    def box(x0, y0, x1, y1):
        return [round(x0 * unit), round(y0 * unit), round(x1 * unit), round(y1 * unit)]

    # Tile with a vertical blue gradient.
    gradient = Image.new("RGBA", (canvas, canvas))
    top, bottom = (59, 130, 246), (29, 78, 216)
    pixels = ImageDraw.Draw(gradient)
    for y in range(canvas):
        pixels.line([(0, y), (canvas, y)], fill=lerp(top, bottom, y / canvas) + (255,))
    mask = Image.new("L", (canvas, canvas))
    ImageDraw.Draw(mask).rounded_rectangle(box(8, 8, 248, 248), radius=round(56 * unit), fill=255)
    image = Image.new("RGBA", (canvas, canvas))
    image.paste(gradient, mask=mask)

    draw = ImageDraw.Draw(image)
    # Keycap: darker base gives depth, white face on top.
    draw.rounded_rectangle(box(48, 60, 208, 214), radius=round(30 * unit), fill=(191, 219, 254, 255))
    draw.rounded_rectangle(box(48, 48, 208, 194), radius=round(30 * unit), fill=(255, 255, 255, 255))
    bolt = [(140, 66), (88, 130), (122, 130), (108, 178), (166, 110), (130, 110), (148, 66)]
    draw.polygon([(x * unit, y * unit) for x, y in bolt], fill=(245, 158, 11, 255))
    return image.resize((size, size), Image.Resampling.LANCZOS)


def main():
    frames = [render(size) for size in SIZES]
    OUTPUT.parent.mkdir(exist_ok=True)
    frames[-1].save(OUTPUT, format="ICO", sizes=[(s, s) for s in SIZES], append_images=frames[:-1])
    print(f"wrote {OUTPUT}")


if __name__ == "__main__":
    main()
