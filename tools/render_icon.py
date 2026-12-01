#!/usr/bin/env python3
"""Export the Desk Switch artwork for native launchers, the tray, and Android."""
from math import hypot
from pathlib import Path

from PIL import Image, ImageChops, ImageOps

ROOT = Path(__file__).resolve().parents[1]
ICONS = ROOT / "assets/icons"
WINDOWS_SIZES = (16, 20, 24, 32, 48, 64, 128, 256)
PNG_SIZES = (*WINDOWS_SIZES, 512)
ANDROID_SOURCE = ROOT / "assets/icon-options/remote-pulse.png"
ANDROID_DRAWABLES = ROOT / "android/app/src/main/res/drawable-nodpi"


def render_desktop():
    with Image.open(ICONS / "desk-switch-master.png") as source:
        artwork = source.convert("RGBA")
    for size in PNG_SIZES:
        canvas = artwork.resize((size, size), Image.Resampling.LANCZOS)
        canvas.save(ICONS / f"desk-switch-{size}.png", optimize=True)
    artwork.save(
        ROOT / "assets/desk-switch.ico",
        sizes=[(size, size) for size in WINDOWS_SIZES],
    )


def render_android():
    with Image.open(ANDROID_SOURCE) as source:
        mark = source.convert("RGBA")
    mark.thumbnail((512, 512), Image.Resampling.LANCZOS)
    ANDROID_DRAWABLES.mkdir(parents=True, exist_ok=True)
    mark.save(ANDROID_DRAWABLES / "remote_brand_mark.png", optimize=True)

    # Android draws the mask inside the 108 dp adaptive layer. Keep the mark
    # inside its centered 66 dp safe circle, including the antialiased edge.
    side = 432
    inner_radius = 131
    alpha = mark.getchannel("A")
    outer_radius = max(
        hypot(x + 0.5 - mark.width / 2, y + 0.5 - mark.height / 2)
        for y in range(mark.height) for x in range(mark.width) if alpha.getpixel((x, y)) >= 40
    )
    scale = inner_radius / outer_radius
    artwork = mark.resize(
        (round(mark.width * scale), round(mark.height * scale)), Image.Resampling.LANCZOS
    )
    foreground = Image.new("RGBA", (side, side))
    foreground.paste(artwork, ((side - artwork.width) // 2, (side - artwork.height) // 2))
    foreground.save(ANDROID_DRAWABLES / "remote_launcher_foreground.png", optimize=True)

    # In themed mode the system tints the whole layer. Knock out the waveform
    # and remote controls so their shape remains legible in a single color.
    red, green, blue, alpha = foreground.split()
    white = ImageChops.darker(ImageChops.darker(red, green), blue)
    cutouts = white.point(lambda value: max(0, min(255, (value - 210) * 7)))
    monochrome = Image.new("RGBA", foreground.size, "white")
    monochrome.putalpha(ImageChops.multiply(alpha, ImageOps.invert(cutouts)))
    monochrome.save(ANDROID_DRAWABLES / "remote_launcher_monochrome.png", optimize=True)


if __name__ == "__main__":
    render_desktop()
    render_android()
