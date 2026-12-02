#!/usr/bin/env python3
# SPDX-License-Identifier: CC-BY-SA-4.0
#
# pointers.py - draws Warpine's system pointers (ADR-0141) into
# assets/pointers/.
#
# Warpine's own artwork: white shapes with a black outline, drawn at SCALE
# times their size and scaled down with their alpha kept (SDL colour cursors
# blend it). Each pointer's hot spot is in src/gui/assets.rs's manifest
# (HOT_SPOTS below lists the same values). Run it from the repository root
# after changing a drawing: python3 assets/src/pointers.py (needs Pillow);
# commit the PNGs it writes with it.
import math
import os
from PIL import Image, ImageDraw

SIZE = 32
SCALE = 8
OUT = os.path.join(os.path.dirname(__file__), "..", "pointers")
WHITE, BLACK = (255, 255, 255, 255), (0, 0, 0, 255)
SAND = (232, 192, 96, 255)
RED = (214, 38, 32, 255)

# The hot spots, in pels from the top-left (the same as the manifest's).
HOT_SPOTS = {
    "arrow": (1, 1), "text": (15, 15), "wait": (15, 15), "move": (15, 15),
    "sizenwse": (15, 15), "sizenesw": (15, 15), "sizewe": (15, 15), "sizens": (15, 15),
    "illegal": (15, 15),
}


def canvas():
    img = Image.new("RGBA", (SIZE * SCALE, SIZE * SCALE), (0, 0, 0, 0))
    return img, ImageDraw.Draw(img)


def s(*v):
    return [round(x * SCALE) for x in v]


def save(img, name):
    img.resize((SIZE, SIZE), Image.Resampling.LANCZOS).save(os.path.join(OUT, name + ".png"), optimize=True)


def outlined(d, points, width=1.0):
    """A white polygon with a black outline `width` pels wide."""
    d.polygon(s(*points), fill=WHITE, outline=BLACK, width=round(width * SCALE))


def arrow():
    img, d = canvas()
    outlined(d, (1, 1, 1, 22, 6, 17.5, 10, 26, 13.5, 24.5, 9.7, 16.3, 16, 16.3))
    save(img, "arrow")


def text():
    img, d = canvas()
    # An I-beam: black core with a white edge, so it shows on any colour.
    for colour, grow in ((WHITE, 1), (BLACK, 0)):
        d.rectangle(s(14.5 - grow, 7 - grow, 16.5 + grow, 24 + grow), fill=colour)
        d.rectangle(s(11 - grow, 6 - grow, 20 + grow, 8 + grow), fill=colour)
        d.rectangle(s(11 - grow, 23 - grow, 20 + grow, 25 + grow), fill=colour)
    save(img, "text")


def wait():
    img, d = canvas()
    # An hourglass: two caps, the glass, sand settling at the bottom.
    outlined(d, (9, 5, 23, 5, 23, 7, 9, 7))
    outlined(d, (9, 25, 23, 25, 23, 27, 9, 27))
    outlined(d, (10, 7, 22, 7, 22, 9, 17, 16, 22, 23, 22, 25, 10, 25, 10, 23, 15, 16, 10, 9))
    d.polygon(s(12.5, 23.8, 19.5, 23.8, 16, 19), fill=SAND)
    d.polygon(s(13, 9, 19, 9, 16, 13), fill=SAND)
    save(img, "wait")


def arrow_points(angle, length=13.0, head=5.0, half=1.5):
    """A two-headed arrow through the centre at `angle` degrees."""
    c, a = 15.5, math.radians(angle)
    ux, uy, vx, vy = math.cos(a), math.sin(a), -math.sin(a), math.cos(a)

    def p(t, w):
        return (c + ux * t + vx * w, c + uy * t + vy * w)

    pts = [p(length, 0), p(length - head, head), p(length - head, half), p(-length + head, half),
           p(-length + head, head), p(-length, 0), p(-length + head, -head), p(-length + head, -half),
           p(length - head, -half), p(length - head, -head)]
    return [v for pt in pts for v in pt]


def sizer(name, angle):
    img, d = canvas()
    outlined(d, arrow_points(angle))
    save(img, name)


def move():
    img, d = canvas()
    # Two double arrows across: both in black, then both again in white one
    # pel smaller, so the crossing has no outline inside.
    for a in (0, 90):
        d.polygon(s(*arrow_points(a)), fill=BLACK)
    for a in (0, 90):
        d.polygon(s(*arrow_points(a, length=11.6, head=4.0, half=0.5)), fill=WHITE)
    save(img, "move")


def illegal():
    img, d = canvas()
    d.ellipse(s(4, 4, 28, 28), fill=WHITE)
    d.ellipse(s(5, 5, 27, 27), fill=RED)
    d.ellipse(s(8.5, 8.5, 23.5, 23.5), fill=WHITE)
    d.line(s(9.5, 22.5, 22.5, 9.5), fill=RED, width=round(3.5 * SCALE))
    save(img, "illegal")


if __name__ == "__main__":
    os.makedirs(OUT, exist_ok=True)
    arrow()
    text()
    wait()
    move()
    sizer("sizewe", 0)
    sizer("sizens", 90)
    sizer("sizenwse", 45)
    sizer("sizenesw", -45)
    illegal()
