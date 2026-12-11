"""Generate the app and tray icons in src-tauri/icons (needs Pillow).

The app icon is the OpenHiNotes tile from frontend/public. The tray icons are
a plain glyph on a coloured tile, because the full logo is unreadable at 16
pixels. A microphone is a dictation: dark = idle, red = recording, amber =
transcribing. Two people on red are a meeting being recorded; a dictation in
the middle of one keeps its microphone and gains a recording dot in the
corner.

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


RED = "#dc2626"


def tray(tile: str, glyph: str, people: bool = False, dot: bool = False, size: int = 32, scale: int = 8) -> Image.Image:
    """A glyph drawn large, then reduced, so its edges come out smooth.

    A microphone, or two people; `dot` adds the mark of a meeting that is
    being recorded while the tile shows something else.
    """
    s = size * scale
    image = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    draw = ImageDraw.Draw(image)
    draw.rounded_rectangle([0, 0, s - 1, s - 1], int(s * 0.22), fill=tile)

    def u(value: float) -> int:  # 0..32 design units to pixels
        return int(round(value * scale))

    def person(x: float, head_y: float, head: float, half: float, top: float, colour: str, grow: float = 0.0) -> None:
        """A head and shoulders; `grow` widens them, to cut a gap around one drawn over another."""
        draw.ellipse([u(x - head - grow), u(head_y - head - grow), u(x + head + grow), u(head_y + head + grow)], fill=colour)
        draw.pieslice([u(x - half - grow), u(top - grow), u(x + half + grow), u(top + 2 * (27.5 - top) + grow)], 180, 360, fill=colour)

    if people:
        # The one behind, then the one in front with a gap of tile around it
        person(21.6, 11.2, 3.5, 6.4, 18.6, glyph)
        draw.rectangle([u(13), u(27.5), u(30), u(32)], fill=tile)
        person(12.4, 10.4, 4.3, 7.6, 17.2, tile, grow=1.5)
        person(12.4, 10.4, 4.3, 7.6, 17.2, glyph)
        # Shoulders end on a straight line
        draw.rectangle([u(2), u(27.5), u(30), u(32)], fill=tile)
        draw.rounded_rectangle([0, 0, s - 1, s - 1], int(s * 0.22), outline=tile, width=1)
    else:
        stroke = u(2.6)
        # Capsule
        draw.rounded_rectangle([u(12), u(5), u(20), u(18.5)], u(4), fill=glyph)
        # Cradle around the lower half of the capsule
        draw.arc([u(8.2), u(7.5), u(23.8), u(22.6)], start=0, end=180, fill=glyph, width=stroke)
        # Stem and foot
        draw.rectangle([u(16) - stroke // 2, u(22), u(16) + stroke // 2, u(26)], fill=glyph)
        draw.rounded_rectangle([u(11.5), u(25.2), u(20.5), u(25.2) + stroke], stroke // 2, fill=glyph)
    if dot:
        # A red dot in a white ring, in the corner: seen on the red tile too
        draw.ellipse([u(18.5), u(0.5), u(31.5), u(13.5)], fill="#ffffff")
        draw.ellipse([u(21.3), u(3.3), u(28.7), u(10.7)], fill=RED)
    if people:
        # What stuck out of the rounded tile is cut away
        mask = Image.new("L", (s, s), 0)
        ImageDraw.Draw(mask).rounded_rectangle([0, 0, s - 1, s - 1], int(s * 0.22), fill=255)
        image.putalpha(mask)
    return image.resize((size, size), Image.LANCZOS)


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    logo = rounded(Image.open(LOGO), 0.2)
    for name, size in (("32x32.png", 32), ("128x128.png", 128), ("icon.png", 512)):
        logo.resize((size, size), Image.LANCZOS).save(OUT / name)
    logo.save(OUT / "icon.ico", sizes=[(n, n) for n in (16, 24, 32, 48, 64, 128, 256)])

    tray("#0b1730", "#2dd4bf").save(OUT / "tray-idle.png")
    tray(RED, "#ffffff").save(OUT / "tray-recording.png")
    tray("#d97706", "#ffffff").save(OUT / "tray-busy.png")
    tray(RED, "#ffffff", people=True).save(OUT / "tray-meeting.png")
    tray(RED, "#ffffff", dot=True).save(OUT / "tray-recording-meeting.png")
    tray("#d97706", "#ffffff", dot=True).save(OUT / "tray-busy-meeting.png")
    print("icons written to", OUT)


if __name__ == "__main__":
    main()
