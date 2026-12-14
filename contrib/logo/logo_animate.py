#!/usr/bin/env python3

"""Scroll in a text logo, rotate once, then optionally type a second artwork.

Python 3.9+, standard library only. Use a UTF-8 terminal with Braille glyphs.
Example: python animate_logo_mirror.py logo.txt title.txt --aspect 2 --type-seconds 3
"""
import argparse
from pathlib import Path
import unicodedata
import math
import os
import shutil
import sys
import time

BITS = ((1, 8), (2, 16), (4, 32), (64, 128))
ALPHABET = ' ' + ''.join(chr(0x2800 + i) for i in range(1, 256))
CSI = '\033['


def build_mirror():
    """Horizontal reflections for the Braille and directional alphabets."""
    table = {}

    def pair(a, b):
        table[a], table[b] = b, a

    # Braille dots 1,2,3,7 share rows with dots 4,5,6,8.
    for n in range(256):
        reflected = ((n & 7) << 3) | ((n & 56) >> 3)
        reflected |= ((n & 64) << 1) | ((n & 128) >> 1)
        pair(chr(0x2800 + n), chr(0x2800 + reflected))

    # Sextant masks are in binary order, omitting empty, left, right, full.
    sextants = {0: ' ', 21: '▌', 42: '▐', 63: '█'}
    codes = iter(range(0x1FB00, 0x1FB3C))
    for n in range(64):
        if n not in sextants:
            sextants[n] = chr(next(codes))
    for n, ch in sextants.items():
        pair(ch, sextants[((n & 21) << 1) | ((n & 42) >> 1)])

    # Each group of 22 diagonal blocks contains 11 reflected pairs.
    for base in (0x1FB3C, 0x1FB52):
        for i in range(11):
            pair(chr(base+i), chr(base+i+11))

    for left, right in zip('▏▎▍▌▋▊▉', '▕🮇🮈▐🮉🮊🮋'):
        pair(left, right)
    for ch in '▀▁▂▃▄▅▆▇▔🮂🮃🮄🮅🮆░▒▓':
        pair(ch, ch)
    for a, b in ('◢◣', '◤◥', '▖▗', '▘▝', '▙▟', '▚▞', '▛▜',
                 '╱╲', '╭╮', '╰╯', '┌┐', '└┘', '/\\', '()', '[]', '{}', '<>'):
        pair(a, b)
    return str.maketrans(table)


MIRROR = build_mirror()


def mirror_lines(lines):
    """Reflect both cell locations and the artwork inside each cell."""
    return [row[::-1].translate(MIRROR) for row in lines]


def unpack(lines):
    """Expand each Unicode cell to two columns of four dots."""
    width = max(map(len, lines))
    rows = []
    for line in lines:
        cells = [ord(c) - 0x2800 if c != ' ' else 0 for c in line.ljust(width)]
        for pair in BITS:
            rows.append(bytes(int(bool(cell & mask)) for cell in cells for mask in pair))
    return rows


def pack(dots):
    lines = []
    for y in range(0, len(dots), 4):
        a, b, c, d = dots[y:y+4]
        lines.append(''.join(ALPHABET[
            a[x] | b[x]<<1 | c[x]<<2 | d[x]<<6 |
            a[x+1]<<3 | b[x+1]<<4 | c[x+1]<<5 | d[x+1]<<7
        ] for x in range(0, len(a), 2)))
    return lines


def resample(src, w, h):
    # Area sampling keeps the thin arcs visible on small terminals.
    if len(src) == h and len(src[0]) == w:
        return src
    def spans(old, new):
        if new > old:
            return [(k, k+1) for k in (int((j+.5)*old/new) for j in range(new))]
        cuts = [round(i*old/new) for i in range(new+1)]
        return list(zip(cuts, cuts[1:]))

    xs = spans(len(src[0]), w)
    ys = spans(len(src), h)
    result = []
    for top, bottom in ys:
        band = src[top:bottom]
        row = bytearray(w)
        for x, (l, r) in enumerate(xs):
            row[x] = sum(sum(line[l:r]) for line in band) >= .38*len(band)*(r-l)
        result.append(row)
    return result


def read_logo(path, *, pad=True):
    """Read plain, single-column text art. Keep indentation and internal gaps."""
    lines = path.read_text(encoding="utf-8-sig").expandtabs(8).splitlines()
    if not any(line.replace("⠀", "").strip() for line in lines):
        raise ValueError("The logo file contains no visible artwork.")
    for line in lines:
        for ch in line:
            if (not ch.isprintable() or unicodedata.category(ch).startswith("M")
                    or unicodedata.east_asian_width(ch) in ("W", "F")):
                raise ValueError(f"Expected single-cell text. Unsupported character U+{ord(ch):04X}.")
    if not pad:
        return lines
    width = max(map(len, lines))
    return [row.ljust(width) for row in lines]


def fit_text(lines, cols=None, rows=None, aspect=None):
    """Resize the first file only. With no override, keep its proportions."""
    w, h = len(lines[0]), len(lines)
    nw = min(w, cols) if cols is not None else w
    ratio = w/h if aspect is None else aspect
    if rows is not None:
        nw = min(nw, max(1, round((rows-1)*ratio)))
    nh = max(1, round(nw/ratio))
    if rows is not None:
        nh = min(nh, max(1, rows-1))
    if (nw, nh) == (w, h):
        return lines
    if is_braille(lines):
        return pack(resample(unpack(lines), 2*nw, 4*nh))
    xs = [int((x+.5)*w/nw) for x in range(nw)]
    return [''.join(lines[int((y+.5)*h/nh)][x] for x in xs) for y in range(nh)]


def is_braille(lines):
    return all(c == ' ' or 0x2800 <= ord(c) <= 0x28ff for line in lines for c in line)


def parse_thickness(value):
    value = value.strip()
    try:
        fraction = float(value[:-1])/100 if value.endswith('%') else float(value)
    except ValueError:
        fraction = -1
    if not 0 <= fraction <= 1:
        raise argparse.ArgumentTypeError("Use a fraction from 0 to 1 or a percentage such as 15%.")
    return fraction


def profile(src, dots):
    """Get the outer silhouette of each row for the extruded edge."""
    bounds = []
    for row in src:
        blank = bytes(1) if dots else ' ⠀'
        bounds.append((len(row)-len(row.lstrip(blank)), len(row.rstrip(blank))))
    return bounds


def turn(src, angle, thickness, dots, bounds, back=None):
    """Project the front, back, and exposed edge around a vertical axis."""
    w = len(src[0])
    co, sn = math.cos(angle), math.sin(angle)
    # Use the reflected face throughout the back half of the turn.
    # Reverse the view axes too, so projection never mirrors it twice.
    if co < 0:
        if back is None:
            src = [row[::-1] for row in src] if dots else mirror_lines(src)
            bounds = profile(src, dots)
        else:
            src, bounds = back
        co, sn = -co, -sn
    if abs(sn) < 1e-12:
        return pack(src) if dots else list(src)
    scale = 1 / max(1, abs(co) + thickness*abs(sn))
    offset = thickness*sn*scale*(1 if co >= 0 else -1)
    center = (1+offset)*w/2
    lookup = []
    if abs(co) > 1e-8:
        for x in range(w):
            u = (x+.5-center)/(co*scale) + w/2
            if 0 <= u < w:
                lookup.append((x, int(u)))
    result = []
    for y, (line, (lo, hi)) in enumerate(zip(src, bounds)):
        out = bytearray(w) if dots else [' ']*w
        if lo < hi:
            for x, u in lookup:
                out[x] = line[u]
            outer = lo if sn >= 0 else hi
            edge = w/2 + (outer-w/2)*co*scale
            left = max(0, round(edge-abs(offset)*w/2))
            right = min(w, round(edge+abs(offset)*w/2))
            for x in range(left, right):
                rim = x in (left, right-1)
                if dots:
                    out[x] = rim or (x+y)%2 == 0
                else:
                    out[x] = '▓' if rim else '▒'
        result.append(out if dots else ''.join(out))
    return pack(result) if dots else result


def enable_ansi():
    if os.name == 'nt':
        import ctypes
        kernel = ctypes.windll.kernel32
        kernel.GetStdHandle.restype = ctypes.c_void_p
        handle = ctypes.c_void_p(kernel.GetStdHandle(-11))
        mode = ctypes.c_ulong()
        if kernel.GetConsoleMode(handle, ctypes.byref(mode)):
            kernel.SetConsoleMode(handle, mode.value | 4)


def draw(lines, color):
    if not color:
        return '\r\n'.join(lines)
    return CSI+'38;2;55;134;224m'+'\r\n'.join(lines)+CSI+'0m'


def emit(text):
    sys.stdout.write(text)
    sys.stdout.flush()


def wait_until(target):
    time.sleep(max(0, target-time.perf_counter()))


def type_art(lines, duration, color):
    """Use absolute deadlines so output overhead does not accumulate."""
    emit(CSI+'?7h'+'\r\n')
    if color:
        emit(CSI+'38;2;55;134;224m')
    text = '\n'.join(lines)
    start = time.perf_counter()
    if duration == 0:
        emit(text.replace('\n', '\r\n'))
        return
    step = duration / max(1, len(text)-1)
    for index, char in enumerate(text):
        deadline = start + step*index
        if deadline > time.perf_counter():
            wait_until(deadline)
        emit('\r\n' if char == '\n' else char)
    wait_until(start + duration)


def play(still, time_print, time_rotate, fps, thickness, color, second=None, time_sublogo=2):
    dots = is_braille(still)
    src = unpack(still) if dots else still
    bounds = profile(src, dots)
    reflected = mirror_lines(still)
    reverse = unpack(reflected) if dots else reflected
    back = (reverse, profile(reverse, dots))
    rewind = '\r' + (CSI+str(len(still)-1)+'A' if len(still)>1 else '')
    enable_ansi()
    try:
        emit(CSI+'?25l'+CSI+'?7l')
        start = time.perf_counter()
        for n, line in enumerate(still):
            wait_until(start + time_print*n/len(still))
            emit(('\r\n' if n else '\r')+draw([line], color))
        wait_until(start+time_print)
        start = time.perf_counter()
        tick = 1
        midpoint_shown = False
        while tick/fps < time_rotate:
            wait_until(start+tick/fps)
            t = min(1, (time.perf_counter()-start)/time_rotate)
            # Smooth acceleration and deceleration; skip late frames.
            if not midpoint_shown and t >= 0.5:
                t = 0.5
                midpoint_shown = True
            angle = math.tau*t*t*(3-2*t)
            emit(rewind+draw(turn(src, angle, thickness, dots, bounds, back), color))
            tick = max(tick+1, int((time.perf_counter()-start)*fps)+1)
        wait_until(start+time_rotate)
        emit(rewind+draw(still, color))
        if second:
            type_art(second, time_sublogo, color)
    finally:
        emit(CSI+'0m'+CSI+'?7h'+CSI+'?25h'+'\r\n')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('logo', type=Path, help='required UTF-8 logo file')
    parser.add_argument('sublogo', nargs='?', type=Path, help='optional text art to type below the logo')
    parser.add_argument('--aspect', type=float, metavar='RATIO',
                        help='rotating logo only: cell height / width. 2 gives 80x40 at 80 columns, 1 gives 80x80. Omit to keep file proportions.')
    parser.add_argument('--time-print', type=float, default=1, help='duration of the initial logo printing, default 1 second')
    parser.add_argument('--time-rotation', type=float, default=3, help='duration of one animated rotation, default 3 seconds')
    parser.add_argument('--time-sublogo', type=float, default=1, metavar='N',
                        help='total sublogo typing time in seconds (default 1, 0 for instant)')
    parser.add_argument('--fps', type=int, default=60, help='target frames per second, default 60')
    parser.add_argument('--thickness', type=parse_thickness, default=.05, help='edge depth relative to width, e.g. 0.05 or 5%% (default)')
    parser.add_argument('--mono', action='store_true', help='use the terminal foreground color')
    parser.add_argument('--still', action='store_true', help='print both inputs without animation')
    parser.add_argument('--mirror', action='store_true', help='print just the reflected 180-degree view')
    args = parser.parse_args()
    if args.aspect is not None and not 0 < args.aspect <= 10:
        parser.error('--aspect must be greater than 0 and at most 10')
    if not 0 <= args.time_sublogo < math.inf:
        parser.error('--type-seconds must be a finite nonnegative number')
    if not (0 < args.time_rotation < math.inf and 1 <= args.fps <= 240):
        parser.error('Use a positive rotation duration and 1–240 fps.')
    if not (0 < args.time_print < math.inf):
        parser.error('Use a positive time-print')
    if hasattr(sys.stdout, 'reconfigure'):
        sys.stdout.reconfigure(encoding='utf-8')
    try:
        still = read_logo(args.logo)
        second = read_logo(args.sublogo, pad=False) if args.sublogo else []
    except (OSError, ValueError) as exc:
        parser.error(str(exc))
    if args.mirror or args.still or not sys.stdout.isatty():
        if args.aspect is not None and len(still[0])/args.aspect > 1000000:
            parser.error('Aspect would produce more than one million rows.')
        still = fit_text(still, aspect=args.aspect)
    if args.mirror:
        print('\n'.join(mirror_lines(still)))
    elif args.still or not sys.stdout.isatty():
        print('\n'.join(still + second))
    else:
        cols, rows = shutil.get_terminal_size()
        # Leave room for the second artwork and shell prompt when possible.
        extra = sum(max(1, math.ceil(len(row)/cols)) for row in second)
        available = rows-extra if extra+2 <= rows else rows
        still = fit_text(still, cols, available, args.aspect)
        play(still, args.time_print, args.time_rotation, args.fps, args.thickness,
             not args.mono and 'NO_COLOR' not in os.environ,
             second, args.time_sublogo)


if __name__ == '__main__':
    try:
        main()
    except KeyboardInterrupt:
        pass
