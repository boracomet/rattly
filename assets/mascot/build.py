#!/usr/bin/env python3
"""Builds Rattly, the rattle-web mascot, as an animated pixel-art SVG.

Rattly is an original character: a blocky rattlesnake coiled around a web
globe. The art is drawn on a coarse grid of square cells, in the chunky pixel
style of the community Mascot Studio skill (https://github.com/Harriszed/mascot-studio):
crisp blocks, discrete poses held with `steps(1, end)`, a transparent canvas
and one still pose under reduced motion.

Edit this file and run `python3 assets/mascot/build.py` to regenerate
`assets/mascot/rattly.svg` and `assets/mascot/rattly-still.svg`.
"""

import math
import os

CELL = 6
W, H = 40, 36

COLORS = {
    "ink": "#1F1A17",
    "white": "#FFFFFF",
    "snake": "#5FA35A",
    "snake_dark": "#3C7240",
    "belly": "#D9E79A",
    "rattle": "#E2A33B",
    "rattle_dark": "#A8711F",
    "tongue": "#D9455B",
    "globe": "#3F8EDB",
    "globe_dark": "#2A63A8",
    "grid": "#D6EAFF",
}

GLOBE_CENTER = (24.0, 15.5)
GLOBE_RADIUS = 10.6


def new_layer():
    return {}


def put(layer, x, y, color):
    if 0 <= x < W and 0 <= y < H:
        layer[(x, y)] = color


def in_globe(x, y):
    cx, cy = GLOBE_CENTER
    return (x + 0.5 - cx) ** 2 + (y + 0.5 - cy) ** 2 <= GLOBE_RADIUS ** 2


def draw_globe_base(layer):
    for y in range(H):
        for x in range(W):
            if in_globe(x, y):
                edge = not all(in_globe(x + dx, y + dy) for dx, dy in ((1, 0), (-1, 0), (0, 1), (0, -1)))
                put(layer, x, y, "globe_dark" if edge else "globe")


def draw_globe_grid(layer, phase):
    """Parallels stay put; meridians slide around the sphere with `phase`."""
    cx, cy = GLOBE_CENTER
    for y in range(H):
        dy = y + 0.5 - cy
        if abs(dy) >= GLOBE_RADIUS - 1:
            continue
        half = math.sqrt(GLOBE_RADIUS ** 2 - dy ** 2)
        # Parallels at the equator and halfway to each pole.
        if round(dy) in (0,) or abs(abs(dy) - GLOBE_RADIUS * 0.5) < 0.5:
            for x in range(W):
                if in_globe(x, y) and abs(x + 0.5 - cx) < half - 1:
                    put(layer, x, y, "grid")
        # Meridians every 45 degrees, only on the visible face.
        for k in range(8):
            angle = math.radians(k * 45 + phase)
            if math.cos(angle) <= 0.05:
                continue
            x = int(math.floor(cx + math.sin(angle) * (half - 0.6)))
            if in_globe(x, y):
                put(layer, x, y, "grid")


def stamp_tube(layer, points, radius, fill, outline):
    """Draws a thick tube along a polyline, outlined, as a pixel snake body."""
    body = set()
    for (x0, y0), (x1, y1) in zip(points, points[1:]):
        steps = int(max(abs(x1 - x0), abs(y1 - y0)) * 4) + 1
        for i in range(steps + 1):
            t = i / steps
            px, py = x0 + (x1 - x0) * t, y0 + (y1 - y0) * t
            for y in range(int(py - radius) - 1, int(py + radius) + 2):
                for x in range(int(px - radius) - 1, int(px + radius) + 2):
                    if (x + 0.5 - px) ** 2 + (y + 0.5 - py) ** 2 <= radius ** 2:
                        body.add((x, y))
    for (x, y) in body:
        edge = not all((x + dx, y + dy) in body for dx, dy in ((1, 0), (-1, 0), (0, 1), (0, -1)))
        put(layer, x, y, outline if edge else fill)
    return body


# The coil: from the tail on the right, under the globe, up the left side.
TAIL_PATH = [(36.0, 11.0), (36.5, 17.0), (35.0, 22.5), (31.5, 25.5)]
COIL_PATH = [(31.5, 25.5), (26.0, 27.0), (19.0, 27.0), (12.0, 26.5), (7.5, 23.5), (5.5, 18.5), (6.0, 14.0), (7.5, 11.5)]


def draw_snake(layer):
    stamp_tube(layer, TAIL_PATH, 1.7, "snake", "snake_dark")
    coil = stamp_tube(layer, COIL_PATH, 2.2, "snake", "snake_dark")
    # A light belly stripe along the lower edge of the coil.
    for (x, y) in coil:
        if (x, y + 1) not in coil and (x, y - 1) in coil and (x, y - 2) in coil and y > 20:
            put(layer, x, y - 1, "belly")
    # Diamond scale marks along the back.
    for (x, y) in [(26, 25), (20, 25), (14, 25), (8, 21), (6, 16), (35, 19), (36, 14)]:
        put(layer, x, y, "snake_dark")


def draw_head(layer):
    # A blocky head that leans over the top left of the globe.
    rows = {
        4: (5, 12),
        5: (4, 13),
        6: (3, 14),
        7: (3, 14),
        8: (3, 14),
        9: (4, 13),
        10: (5, 11),
    }
    cells = set()
    for y, (x0, x1) in rows.items():
        for x in range(x0, x1 + 1):
            cells.add((x, y))
    for (x, y) in cells:
        edge = not all((x + dx, y + dy) in cells for dx, dy in ((1, 0), (-1, 0), (0, 1), (0, -1)))
        put(layer, x, y, "snake_dark" if edge else "snake")
    # A lighter jaw line.
    for x in range(6, 13):
        put(layer, x, 9, "belly")


def draw_eyes(layer, open_):
    for ex in (7, 11):
        if open_:
            put(layer, ex, 6, "ink")
            put(layer, ex + 1, 6, "ink")
            put(layer, ex, 7, "ink")
            put(layer, ex + 1, 7, "ink")
            put(layer, ex, 6, "white")
        else:
            put(layer, ex, 7, "ink")
            put(layer, ex + 1, 7, "ink")


def draw_tongue(layer):
    put(layer, 14, 8, "tongue")
    put(layer, 15, 8, "tongue")
    put(layer, 16, 7, "tongue")
    put(layer, 16, 9, "tongue")


def draw_rattle(layer, shake):
    """Three stacked segments that taper towards the tip, with dark seams."""
    segments = [(9, 34, 4), (6, 34, 4), (3, 35, 2)]
    for top, x0, width in segments:
        x0 += shake
        for dx in range(width):
            put(layer, x0 + dx, top, "rattle")
            put(layer, x0 + dx, top + 1, "rattle")
            put(layer, x0 + dx, top + 2, "rattle_dark")
        put(layer, x0 + width - 1, top, "rattle_dark")
        put(layer, x0 + width - 1, top + 1, "rattle_dark")


BOUNDS = [W, H, 0, 0]


def rects(layer):
    """Merges runs of one color on a row into single rectangles."""
    out = []
    for y in range(H):
        x = 0
        while x < W:
            color = layer.get((x, y))
            if color is None:
                x += 1
                continue
            start = x
            while x < W and layer.get((x, y)) == color:
                x += 1
            BOUNDS[0] = min(BOUNDS[0], start)
            BOUNDS[1] = min(BOUNDS[1], y)
            BOUNDS[2] = max(BOUNDS[2], x)
            BOUNDS[3] = max(BOUNDS[3], y + 1)
            out.append(
                f'<rect x="{start * CELL}" y="{y * CELL}" width="{(x - start) * CELL}" height="{CELL}" fill="{COLORS[color]}"/>'
            )
    return "".join(out)


def keyframes(name, frame, count):
    """A frame-hold animation: visible only during its slice of the loop."""
    start = 100.0 * frame / count
    end = 100.0 * (frame + 1) / count
    if frame == 0:
        return f"@keyframes {name}{{0%{{opacity:1}}{end:.3f}%{{opacity:0}}100%{{opacity:0}}}}"
    return f"@keyframes {name}{{0%{{opacity:0}}{start:.3f}%{{opacity:1}}{end:.3f}%{{opacity:0}}100%{{opacity:0}}}}"


def animated_layer(prefix, frames, duration):
    """`frames` is a list of (layer, hold count). Each pose holds for its count."""
    total = sum(hold for _, hold in frames)
    css, groups, at = [], [], 0
    for index, (layer, hold) in enumerate(frames):
        name = f"{prefix}{index}"
        start = 100.0 * at / total
        end = 100.0 * (at + hold) / total
        if at == 0:
            css.append(f"@keyframes {name}{{0%{{opacity:1}}{end:.3f}%{{opacity:0}}100%{{opacity:0}}}}")
        else:
            css.append(
                f"@keyframes {name}{{0%{{opacity:0}}{start:.3f}%{{opacity:1}}{end:.3f}%{{opacity:0}}100%{{opacity:0}}}}"
            )
        css.append(f".{name}{{animation:{name} {duration}s steps(1,end) infinite}}")
        groups.append(f'<g class="pose {name}">{rects(layer)}</g>')
        at += hold
    return "".join(css), "".join(groups)


def build(animated):
    BOUNDS[:] = [W, H, 0, 0]
    globe = new_layer()
    draw_globe_base(globe)
    body = new_layer()
    draw_snake(body)
    draw_head(body)

    parts_css, parts_svg = [], []
    if animated:
        globe_frames = []
        for phase in (0, 15, 30, 45):
            layer = new_layer()
            draw_globe_grid(layer, phase)
            globe_frames.append((layer, 1))
        css, svg = animated_layer("g", globe_frames, 1.6)
        parts_css.append(css)
        globe_svg = svg

        rattle_frames = []
        for shake in (0, 1, 0, -1):
            layer = new_layer()
            draw_rattle(layer, shake)
            rattle_frames.append((layer, 1))
        css, rattle_svg = animated_layer("r", rattle_frames, 0.32)
        parts_css.append(css)

        tongue_out = new_layer()
        draw_tongue(tongue_out)
        css, tongue_svg = animated_layer("t", [(tongue_out, 3), (new_layer(), 13)], 3.2)
        parts_css.append(css)

        eyes_open = new_layer()
        draw_eyes(eyes_open, True)
        eyes_shut = new_layer()
        draw_eyes(eyes_shut, False)
        css, eyes_svg = animated_layer("e", [(eyes_open, 22), (eyes_shut, 1), (eyes_open, 1)], 4.8)
        parts_css.append(css)
    else:
        grid = new_layer()
        draw_globe_grid(grid, 0)
        globe_svg = rects(grid)
        rattle = new_layer()
        draw_rattle(rattle, 0)
        rattle_svg = rects(rattle)
        tongue = new_layer()
        draw_tongue(tongue)
        tongue_svg = rects(tongue)
        eyes = new_layer()
        draw_eyes(eyes, True)
        eyes_svg = rects(eyes)

    style = ""
    if animated:
        style = (
            "<style>"
            + "".join(parts_css)
            + "@media (prefers-reduced-motion: reduce){.pose{animation:none!important;opacity:0}"
            + ".g0,.r0,.t0,.e0{opacity:1}}"
            + "</style>"
        )
    content = (
        rects(globe)
        + globe_svg
        + rects(body)
        + eyes_svg
        + tongue_svg
        + rattle_svg
    )
    x0, y0 = (BOUNDS[0] - 1) * CELL, (BOUNDS[1] - 1) * CELL
    width, height = (BOUNDS[2] - BOUNDS[0] + 2) * CELL, (BOUNDS[3] - BOUNDS[1] + 2) * CELL
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{x0} {y0} {width} {height}" '
        f'width="{width}" height="{height}" shape-rendering="crispEdges" role="img" '
        f'aria-label="Rattly, the rattle-web mascot: a pixel rattlesnake coiled around a web globe">'
        f"<title>Rattly, the rattle-web mascot</title>"
        + style
        + content
        + "</svg>\n"
    )


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    with open(os.path.join(here, "rattly.svg"), "w") as f:
        f.write(build(True))
    with open(os.path.join(here, "rattly-still.svg"), "w") as f:
        f.write(build(False))
    print("wrote rattly.svg and rattly-still.svg")


if __name__ == "__main__":
    main()
