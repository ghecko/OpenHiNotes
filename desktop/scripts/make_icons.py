"""Generate the app and tray icons in src-tauri/icons (needs Pillow).

The app icon is the OpenHiNotes tile from frontend/public. The tray icons are
a plain microphone on a coloured tile, because the full logo is unreadable at
16 pixels: dark = idle, red = recording, amber = transcribing.

    python desktop/scripts/make_icons.py
"""
from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "desktop" / "src-tauri" / "icons"
LOGO = ROOT / "frontend" / "public" / "logo-tile.png"


def rounded(image: Image.Image, radius_ratio: float) -> Image.Image:
    """The image with transparent rounded corners."""
    image = image.convert("RGBA")
    mask = Image.new("L", image.size, 0)
    radius = int(min(image.size) * radius_ratio)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, image.width - 1, image.height - 1], radius, fill=255)
    image.putalpha(mask)
    return image


def tray(tile: str, glyph: str, size: int = 32, scale: int = 8) -> Image.Image:
    """A microphone drawn large, then reduced, so its edges come out smooth."""
    s = size * scale
    image = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    draw = ImageDraw.Draw(image)
    draw.rounded_rectangle([0, 0, s - 1, s - 1], int(s * 0.22), fill=tile)

    def u(value: float) -> int:  # 0..32 design units to pixels
        return int(round(value * scale))

    stroke = u(2.6)
    # Capsule
    draw.rounded_rectangle([u(12), u(5), u(20), u(18.5)], u(4), fill=glyph)
    # Cradle around the lower half of the capsule
    draw.arc([u(8.2), u(7.5), u(23.8), u(22.6)], start=0, end=180, fill=glyph, width=stroke)
    # Stem and foot
    draw.rectangle([u(16) - stroke // 2, u(22), u(16) + stroke // 2, u(26)], fill=glyph)
    draw.rounded_rectangle([u(11.5), u(25.2), u(20.5), u(25.2) + stroke], stroke // 2, fill=glyph)
    return image.resize((size, size), Image.LANCZOS)


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    logo = rounded(Image.open(LOGO), 0.2)
    for name, size in (("32x32.png", 32), ("128x128.png", 128), ("icon.png", 512)):
        logo.resize((size, size), Image.LANCZOS).save(OUT / name)
    logo.save(OUT / "icon.ico", sizes=[(n, n) for n in (16, 24, 32, 48, 64, 128, 256)])

    tray("#0b1730", "#2dd4bf").save(OUT / "tray-idle.png")
    tray("#dc2626", "#ffffff").save(OUT / "tray-recording.png")
    tray("#d97706", "#ffffff").save(OUT / "tray-busy.png")
    print("icons written to", OUT)


if __name__ == "__main__":
    main()
