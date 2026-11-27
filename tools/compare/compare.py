"""Compare two window screenshots of the same fixed screen (screen.py), drawn by two programs.

usage: compare.py <ours.png> <theirs.png> [out-prefix]

Steps: find each screenshot's terminal area (the biggest block of the page background colour), the first ink of the
ruler line (row 0 is 80 digits), measure the digit pitch, align the two by the ruler's first digit, then count how
many pixels differ in the 80x20 cell block, overall and row by row.
"""
import sys
import numpy as np
from PIL import Image

BG = np.array([0x21, 0x25, 0x2B])  # atom-one-dark page background, the same in both programs
CELL_H = 18
ROWS = 20
COLS = 80


def load(path):
    """Read a screenshot as an int16 RGB array."""
    return np.asarray(Image.open(path).convert("RGB")).astype(np.int16)


def ink_mask(img):
    """True where a pixel differs clearly from the page background."""
    return np.abs(img - BG).sum(axis=2) > 60


def terminal_box(img):
    """Bounding box (x0, y0, x1, y1) of the rows and columns that are mostly page background."""
    bg = np.abs(img - BG).sum(axis=2) <= 6
    cols = np.where(bg.mean(axis=0) > 0.30)[0]
    rows = np.where(bg.mean(axis=1) > 0.30)[0]
    return cols.min(), rows.min(), cols.max() + 1, rows.max() + 1


def first_ink(img, box):
    """Top-left ink position of the ruler line: the first ink row, then the first ink column in that band."""
    x0, y0, x1, y1 = box
    mask = ink_mask(img[y0:y1, x0:x1])
    ys = np.where(mask.any(axis=1))[0]
    top = ys.min()
    band = mask[top : top + 14]
    left = np.where(band.any(axis=0))[0].min()
    return x0 + left, y0 + top


def pitch(img, first):
    """Digit pitch from the ruler: the column of the first ink of each of the 80 digits is found by gaps."""
    fx, fy = first
    band = ink_mask(img[fy : fy + 14, fx : fx + 8 * COLS + 16])
    cols = band.any(axis=0)
    starts = [i for i in range(1, len(cols)) if cols[i] and not cols[i - 1]]
    return starts


def ruler_origin(img):
    """Top-left of the ruler row ink in a screenshot of ours: the first row of the window body that has light ink."""
    light = img.sum(axis=2) > 450
    rows = np.where(light[75:200, 60:300].any(axis=1))[0]
    top = 75 + rows.min()
    cols = np.where(light[top : top + 14, 40:300].any(axis=0))[0]
    return 40 + cols.min(), top


def ruler_search_start(img):
    """Where to start looking for the ruler in a screenshot of herdr-app: just inside the terminal's left padding."""
    bg = np.abs(img - BG).sum(axis=2) <= 6
    cols = np.where(bg[200:300].mean(axis=0) > 0.5)[0]
    return int(cols.min()), 120


def main():
    ours, theirs = load(sys.argv[1]), load(sys.argv[2])
    prefix = sys.argv[3] if len(sys.argv) > 3 else "/tmp/dogr-compare/cmp"
    # Align by template matching: the ruler row (80 digits) of ours is searched in theirs, at whole pixels.
    # The search window in theirs is the top-left region of its terminal (the pane header is above it).
    firsts = {}
    ours_first = ruler_origin(ours)
    tx0, ty0 = ruler_search_start(theirs)
    tmpl = ours[ours_first[1] : ours_first[1] + 14, ours_first[0] : ours_first[0] + 8 * COLS]
    best = None
    for yy in range(ty0, ty0 + 40):
        for xx in range(tx0, tx0 + 60):
            win = theirs[yy : yy + 14, xx : xx + 8 * COLS]
            if win.shape != tmpl.shape:
                continue
            score = np.abs(win - tmpl).sum()
            if best is None or score < best[0]:
                best = (score, xx, yy)
    print("ruler match: sum abs diff", best[0], "at", best[1:], "ours ruler at", ours_first, "pixels", tmpl.shape[0] * tmpl.shape[1])
    firsts["ours"] = ours_first
    firsts["theirs"] = (best[1], best[2])
    dx = firsts["theirs"][0] - firsts["ours"][0]
    dy = firsts["theirs"][1] - firsts["ours"][1]
    print(f"offset theirs-ours: dx={dx} dy={dy}")
    # Cut the cell block out of both, starting at the same ink offset, 4 px above and 2 px left of the first digit.
    ox, oy = firsts["ours"][0] - 2, firsts["ours"][1] - 4
    tx, ty = firsts["theirs"][0] - 2, firsts["theirs"][1] - 4
    w, h = COLS * 8 + 8, ROWS * CELL_H + 4
    a = ours[oy : oy + h, ox : ox + w]
    b = theirs[ty : ty + h, tx : tx + w]
    if a.shape != b.shape:
        print("shapes differ", a.shape, b.shape)
        return
    diff = np.abs(a - b).sum(axis=2)
    print(f"block {w}x{h}: pixels differing by >30: {(diff > 30).mean() * 100:.3f}%  >120: {(diff > 120).mean() * 100:.3f}%  mean abs diff per channel {np.abs(a - b).mean():.3f}")
    for r in range(ROWS):
        y0 = 4 + r * CELL_H - 2
        seg = diff[max(y0, 0) : y0 + CELL_H]
        print(f"  row {r:2}: >30: {(seg > 30).mean() * 100:6.3f}%  >120: {(seg > 120).mean() * 100:6.3f}%")
    Image.fromarray(np.clip(a, 0, 255).astype(np.uint8)).save(prefix + "-ours.png")
    Image.fromarray(np.clip(b, 0, 255).astype(np.uint8)).save(prefix + "-theirs.png")
    Image.fromarray(np.clip(diff, 0, 255).astype(np.uint8)).save(prefix + "-diff.png")


main()
