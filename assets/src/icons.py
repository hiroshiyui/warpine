#!/usr/bin/env python3
# SPDX-License-Identifier: CC-BY-SA-4.0
#
# icons.py - draws Warpine's system icons (ADR-0141) into assets/icons/.
#
# Warpine's own artwork: each icon is drawn with simple shapes at SCALE
# times its size and scaled down, so its edges are smooth, then made
# either opaque or transparent per pel (alpha at least half: opaque), as
# PM's icons are. Run it from the repository root after changing a
# drawing: python3 assets/src/icons.py (needs Pillow); commit the PNGs it
# writes with it.
import os
from PIL import Image, ImageDraw

SIZE = 32
SCALE = 8
OUT = os.path.join(os.path.dirname(__file__), "..", "icons")

# Colours, Warp 4 in spirit: saturated fills with darker outlines.
RED, RED_DARK = (214, 38, 32), (128, 16, 12)
BLUE, BLUE_DARK, BLUE_LIGHT = (36, 92, 196), (16, 44, 112), (110, 160, 232)
YELLOW, YELLOW_DARK = (250, 210, 40), (150, 110, 0)
WHITE, BLACK, GREY, GREY_LIGHT = (255, 255, 255), (0, 0, 0), (128, 128, 128), (208, 208, 208)
TAN, TAN_DARK, TAN_LIGHT = (232, 192, 96), (140, 96, 24), (248, 224, 152)
NAVY = (0, 0, 128)


def canvas():
    img = Image.new("RGBA", (SIZE * SCALE, SIZE * SCALE), (0, 0, 0, 0))
    return img, ImageDraw.Draw(img)


def s(*v):
    """Icon pels to canvas pels."""
    return [round(x * SCALE) for x in v]


def save(img, name):
    small = img.resize((SIZE, SIZE), Image.Resampling.LANCZOS)
    px = small.load()
    for y in range(SIZE):
        for x in range(SIZE):
            r, g, b, a = px[x, y]
            px[x, y] = (r, g, b, 255) if a >= 128 else (0, 0, 0, 0)
    small.save(os.path.join(OUT, name + ".png"), optimize=True)


def disc(d, fill, edge, light=None):
    d.ellipse(s(1, 1, 31, 31), fill=edge)
    d.ellipse(s(2.5, 2.5, 29.5, 29.5), fill=fill)
    if light:
        d.ellipse(s(6, 4, 22, 14), fill=light + (110,))


def error():
    img, d = canvas()
    disc(d, RED, RED_DARK)
    # A white bar across: no entry.
    d.rounded_rectangle(s(7, 13, 25, 19), radius=1.5 * SCALE, fill=WHITE)
    save(img, "error")


def information():
    img, d = canvas()
    disc(d, BLUE, BLUE_DARK)
    d.ellipse(s(13.5, 6.5, 18.5, 11.5), fill=WHITE)
    d.rounded_rectangle(s(13.5, 13.5, 18.5, 25.5), radius=1 * SCALE, fill=WHITE)
    save(img, "information")


def question():
    img, d = canvas()
    disc(d, BLUE, BLUE_DARK)
    # The hook: an arc, then a short stem down the middle; a dot below.
    d.arc(s(10, 5.5, 22, 16.5), start=180, end=60, fill=WHITE, width=3 * SCALE)
    d.line(s(19.6, 14.4, 16.5, 17, 16.5, 20), fill=WHITE, width=3 * SCALE, joint="curve")
    d.ellipse(s(14.5, 21.5, 18.5, 25.5), fill=WHITE)
    save(img, "question")


def warning():
    img, d = canvas()
    d.polygon(s(16, 1.5, 31, 29, 1, 29), fill=YELLOW_DARK)
    d.polygon(s(16, 5, 28.2, 27.4, 3.8, 27.4), fill=YELLOW)
    d.rounded_rectangle(s(14.4, 10.5, 17.6, 21), radius=1 * SCALE, fill=BLACK)
    d.ellipse(s(14.3, 22.3, 17.7, 25.7), fill=BLACK)
    save(img, "warning")


def page(d, x1, y1, x2, y2, fold=6):
    d.polygon(s(x1, y1, x2 - fold, y1, x2, y1 + fold, x2, y2, x1, y2), fill=BLACK)
    d.polygon(s(x1 + 1, y1 + 1, x2 - fold - 0.4, y1 + 1, x2 - 1, y1 + fold + 0.4, x2 - 1, y2 - 1, x1 + 1, y2 - 1), fill=WHITE)
    d.polygon(s(x2 - fold, y1, x2 - fold, y1 + fold, x2, y1 + fold), fill=GREY_LIGHT, outline=BLACK, width=SCALE)
    for y in range(int(y1 + fold + 3), int(y2 - 2), 3):
        d.line(s(x1 + 3, y, x2 - 3, y), fill=GREY, width=SCALE)


def file():
    img, d = canvas()
    page(d, 6, 1, 26, 31)
    save(img, "file")


def multfile():
    img, d = canvas()
    page(d, 11, 1, 29, 25)
    page(d, 3, 7, 21, 31)
    save(img, "multfile")


def folder():
    img, d = canvas()
    # The back with its tab, then the front flap, lighter at the top.
    d.rounded_rectangle(s(2, 5, 14, 12), radius=1.5 * SCALE, fill=TAN_DARK)
    d.rounded_rectangle(s(2, 8, 30, 28), radius=1.5 * SCALE, fill=TAN_DARK)
    d.rounded_rectangle(s(3, 9, 29, 27), radius=1 * SCALE, fill=TAN)
    d.polygon(s(2, 13, 30, 13, 30, 28, 2, 28), fill=TAN_DARK)
    d.polygon(s(3, 14, 29, 14, 29, 27, 3, 27), fill=TAN)
    d.line(s(3.5, 15, 28.5, 15), fill=TAN_LIGHT, width=SCALE)
    save(img, "folder")


def program():
    img, d = canvas()
    # A window: frame, navy title bar with a system-menu square, client.
    d.rectangle(s(2, 4, 30, 28), fill=BLACK)
    d.rectangle(s(3, 5, 29, 27), fill=WHITE)
    d.rectangle(s(3, 5, 29, 10), fill=NAVY)
    d.rectangle(s(4.5, 6.5, 7.5, 8.5), fill=GREY_LIGHT)
    d.rectangle(s(5, 13, 18, 14), fill=GREY)
    d.rectangle(s(5, 17, 24, 18), fill=GREY)
    d.rectangle(s(5, 21, 14, 22), fill=GREY)
    save(img, "program")


if __name__ == "__main__":
    os.makedirs(OUT, exist_ok=True)
    for draw in (error, information, question, warning, file, multfile, folder, program):
        draw()
