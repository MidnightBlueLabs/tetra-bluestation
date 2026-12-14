#!/usr/bin/env python3

"""Convert a dark logo on white or transparency to UTF-8 terminal art.

Python 3.10+   python -m pip install numpy pillow pymupdf scipy
python logo_art.py bluestation_noname.svg -w 80
python logo_art.py bluestation_noname.svg -w 120 -m directional -o logo.txt
python logo_art.py bluestation_noname.svg -w 80 --aspect 1 --threshold 88
python logo_art.py bluestation_noname.svg -w 80 --pad-height 80

Aspect is cell height / cell width. For 9 by 16 pixel cells use --aspect 1.778.
Braille needs a font with U+2800..28FF. Directional also needs Unicode
Symbols for Legacy Computing. No system font is needed for generation.
"""
import argparse
import math
from pathlib import Path
import sys
import unicodedata

import numpy as np
from PIL import Image, ImageOps


def load_logo(path, width, invert):
    if path.suffix.lower() == ".svg":
        import pymupdf
        with pymupdf.open(path) as doc:
            page = doc[0]
            scale = max(2400, width * 24) / max(page.rect.width, page.rect.height)
            scale = max(0.01, round(scale, 1))
            pix = page.get_pixmap(matrix=pymupdf.Matrix(scale, scale), alpha=invert)
            image = Image.frombytes("RGBa" if invert else "RGB", (pix.width, pix.height), pix.samples).convert("RGBA")
    else:
        with Image.open(path) as src:
            image = ImageOps.exif_transpose(src).convert("RGBA")
    bg = Image.new("RGBA", image.size, "black" if invert else "white")
    gray = Image.alpha_composite(bg, image).convert("L")
    ink = gray if invert else ImageOps.invert(gray)
    bounds = ink.getbbox()
    if not bounds:
        raise ValueError("No visible foreground. Try --invert for a light logo.")
    peak = ink.getextrema()[1]
    return ink.point(lambda v: min(255, v * max(1.44, 255 / peak))).crop(bounds)


def braille(ink, width, height, threshold):
    # Unicode numbers dots down each column, with dots 7 and 8 at the bottom.
    bits = np.array([[1, 8], [2, 16], [4, 32], [64, 128]])[:, None, :]
    pixels = np.asarray(ink.resize((width * 2, height * 4), Image.Resampling.BOX))
    cells = (pixels > threshold).reshape(height, 4, width, 2)
    codes = (cells * bits).sum(axis=(1, 3))
    return ["".join(chr(0x2800 + v) if v else " " for v in row) for row in codes]


def glyphs(size):
    """Build coverage masks from Unicode block geometry, independent of fonts."""
    y, x = (np.mgrid[:size, :size] + 0.5) / size
    masks = {" ": x < 0, "█": x < 1, "◢": x+y >= 1, "◣": y >= x,
             "◤": x+y < 1, "◥": y < x, "▐": x >= .5, "▔": y < .125,
             "▕": x >= .875, "▀": y < .5}
    for i in range(1, 8):
        masks[chr(0x2580+i)] = y >= 1-i/8
        masks[chr(0x2590-i)] = x < i/8
    for i, n in enumerate((2, 3, 5, 6, 7)):
        masks[chr(0x1FB82+i)] = y < n/8
        masks[chr(0x1FB87+i)] = x >= 1-n/8
    sextant = 1 + (x >= .5) + 2 * (3*y).astype(int)
    for code in range(0x1FB00, 0x1FB3C):
        digits = unicodedata.name(chr(code)).split("-")[-1]
        masks[chr(code)] = np.isin(sextant, list(map(int, digits)))

    def point(label):
        px = {"LEFT": 0, "CENTRE": .5, "RIGHT": 1}[label.split()[-1]]
        py = 1/3 if "MIDDLE" in label else 0
        return px, py if label.startswith("UPPER") else 1-py

    # A diagonal block fills the half-plane containing its named corner.
    for code in range(0x1FB3C, 0x1FB68):
        corner, segment = unicodedata.name(chr(code)).split(" BLOCK DIAGONAL ")
        (ax, ay), (bx, by) = map(point, segment.split(" TO "))
        def side(u, v):
            return (bx-ax)*(v-ay) - (by-ay)*(u-ax)
        masks[chr(code)] = side(x, y) * side(*point(corner)) > 0
    return np.array(list(masks)), np.array(list(masks.values()), dtype=np.float32)


def directional(ink, width, height):
    from scipy.ndimage import gaussian_filter
    size = 24
    chars, atlas = glyphs(size)
    image = ink.resize((width*size, height*size), Image.Resampling.BOX)
    grid = np.asarray(image).reshape(height, size, width, size).transpose(0, 2, 1, 3)
    # Compare fine edges and broad shapes. Skip empty tiles to save memory.
    r, c = np.where(grid.max(axis=(2, 3)) > 0)
    tiles = grid[r, c].astype(np.float32) / 255
    loss = np.zeros((len(r), len(chars)), dtype=np.float32)
    for sigma, weight in [(1, .35), (4, 1)]:
        def blur(data):
            return gaussian_filter(data, (0, sigma, sigma)).reshape(len(data), -1)
        reference = blur(atlas)
        loss += weight * ((reference**2).sum(1) - 2*blur(tiles) @ reference.T)

    # Refine alternate cells so adjoining strokes meet across boundaries.
    ids = np.zeros((height+2, width+2), dtype=int)
    r, c = r+1, c+1
    ids[r, c] = loss.argmin(1)
    edges = [atlas[:, 0], atlas[:, -1], atlas[:, :, 0], atlas[:, :, -1]]
    costs = []
    for edge, opposite in zip(edges, [edges[1], edges[0], edges[3], edges[2]]):
        costs.append(((opposite[:, None] - edge[None, :])**2).sum(2))
    for _ in range(5):
        for parity in (0, 1):
            pick = (r+c) % 2 == parity
            i, j = r[pick], c[pick]
            score = loss[pick]
            for cost, (dy, dx) in zip(costs, [(-1, 0), (1, 0), (0, -1), (0, 1)]):
                score += 1.25 * cost[ids[i+dy, j+dx]]
            ids[i, j] = score.argmin(1)
    return ["".join(row) for row in chars[ids[1:-1, 1:-1]]]


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("input", type=Path, help="SVG, PNG, or another Pillow-readable image")
    parser.add_argument("-w", "--width", type=int, default=80, help="columns (default 80)")
    parser.add_argument("-m", "--mode", choices=["braille", "directional"], default="braille")
    parser.add_argument("--aspect", type=float, default=2, help="cell height divided by width (default 2)")
    parser.add_argument("--height", type=int, help="force visible rows, overriding aspect")
    parser.add_argument("--pad-height", type=int, help="center vertically inside this many rows")
    parser.add_argument("--threshold", type=int, default=98, help="Braille ink cutoff 0–254, lower for thicker strokes")
    parser.add_argument("--invert", action="store_true", help="use a light logo on a dark background")
    parser.add_argument("-o", "--output", type=Path, help="write UTF-8 text instead of printing")
    args = parser.parse_args()
    if args.width < 1 or (args.height is not None and args.height < 1):
        parser.error("Width and height must be positive.")
    if not math.isfinite(args.aspect) or args.aspect <= 0 or not 0 <= args.threshold <= 254:
        parser.error("Use a positive finite aspect and a threshold from 0 to 254.")
    try:
        ink = load_logo(args.input, args.width, args.invert)
        h = args.height or max(1, round(args.width * ink.height / ink.width / args.aspect))
        pad = 0 if args.pad_height is None else args.pad_height - h
        if pad < 0:
            parser.error(f"Padding needs at least {h} rows.")
        if args.mode == "braille":
            rows = braille(ink, args.width, h, args.threshold)
        else:
            rows = directional(ink, args.width, h)
        blank = " " * args.width
        rows = [blank]*(pad//2) + rows + [blank]*(pad-pad//2)
        text = "\n".join(rows) + "\n"
        if args.output:
            if args.output.resolve() == args.input.resolve():
                parser.error("Choose an output path different from your input.")
            args.output.write_bytes(text.encode("utf-8"))
        else:
            sys.stdout.buffer.write(text.encode("utf-8"))
    except (OSError, ValueError, ImportError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
