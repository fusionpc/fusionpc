"""Makes FusionPC's icon files from fusionpc-app-icon.html, with the standard library only:
crates/app/assets/fusionpc-256.png and fusionpc.ico.

Edge draws the page on a clear background, once for the large sizes and once for the small ones, and
each size is averaged down from its 1024-pixel drawing. Run by hand after the drawing changes; the app
never runs it. Then `cargo xtask assets --write` updates the hashes.
"""

import struct
import subprocess
import tempfile
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
ASSETS = HERE.parents[1] / "crates" / "app" / "assets"
EDGE = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"
DRAWN = 1024
SIZES = [256, 128, 64, 48, 40, 32, 24, 20, 16]
SMALL = 24  # this size and below take the small drawing


def draw(small, work):
    picture = work / f"{int(small)}.png"
    subprocess.run(
        [EDGE, "--headless=new", "--disable-gpu", "--hide-scrollbars", "--force-device-scale-factor=1",
         "--default-background-color=00000000", f"--user-data-dir={work / 'edge'}",
         f"--window-size={DRAWN},{DRAWN}", f"--screenshot={picture}",
         f"{(HERE / 'fusionpc-app-icon.html').as_uri()}?size={DRAWN}&small={int(small)}"],
        check=True, capture_output=True, timeout=120)
    return read_png(picture.read_bytes())


def read_png(data):
    """The rows of an 8-bit RGBA PNG that is not interlaced, which is what Edge writes here."""
    width, height, depth, color, _, _, interlaced = struct.unpack(">IIBBBBB", data[16:29])
    if (width, height, depth, color, interlaced) != (DRAWN, DRAWN, 8, 6, 0):
        raise SystemExit(f"Not the picture expected: {width}x{height}, depth {depth}, colour {color}")
    packed, at = b"", 8
    while at < len(data):
        length, kind = struct.unpack(">I4s", data[at:at + 8])
        if kind == b"IDAT":
            packed += data[at + 8:at + 8 + length]
        at += length + 12
    raw, stride, before, rows = zlib.decompress(packed), width * 4, bytes(width * 4), []
    for y in range(height):
        start = y * (stride + 1)
        rule, row = raw[start], bytearray(raw[start + 1:start + 1 + stride])
        for i in range(stride):
            left = row[i - 4] if i >= 4 else 0
            up = before[i]
            corner = before[i - 4] if i >= 4 else 0
            if rule == 1:
                add = left
            elif rule == 2:
                add = up
            elif rule == 3:
                add = (left + up) // 2
            elif rule == 4:
                guess = left + up - corner
                near = [abs(guess - left), abs(guess - up), abs(guess - corner)]
                add = (left, up, corner)[near.index(min(near))]
            else:
                add = 0
            row[i] = (row[i] + add) & 255
        rows.append(bytes(row))
        before = rows[-1]
    return rows


def shares(size):
    """For each pixel of the scaled picture, the drawn pixels it covers and how much of each."""
    step, out = DRAWN / size, []
    for i in range(size):
        a, b = i * step, (i + 1) * step
        out.append([(k, min(b, k + 1) - max(a, k)) for k in range(int(a), min(DRAWN, int(b) + 1))
                    if min(b, k + 1) > max(a, k)])
    return out


def scaled_png(rows, size):
    cover, lines = shares(size), []
    for down in cover:
        line = bytearray([0])
        for across in cover:
            red = green = blue = alpha = area = 0.0
            for y, h in down:
                row = rows[y]
                for x, w in across:
                    r, g, b, a = row[x * 4:x * 4 + 4]
                    part = w * h
                    area += part
                    alpha += a * part
                    # Weighted by its opacity, so clear pixels do not darken the edges.
                    red += r * a * part
                    green += g * a * part
                    blue += b * a * part
            if alpha:
                line += bytes(round(v) for v in (red / alpha, green / alpha, blue / alpha, alpha / area))
            else:
                line += bytes(4)
        lines.append(bytes(line))

    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))

    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(b"".join(lines), 9)) + chunk(b"IEND", b""))


def main():
    # Edge may hold its profile a moment longer than it runs.
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
        large, small = draw(False, Path(folder)), draw(True, Path(folder))
    pictures = [(size, scaled_png(small if size <= SMALL else large, size)) for size in SIZES]
    (ASSETS / "fusionpc-256.png").write_bytes(pictures[0][1])
    head, body, at = struct.pack("<HHH", 0, 1, len(pictures)), b"", 6 + 16 * len(pictures)
    for size, png in pictures:
        # 256 is written as 0.
        head += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(png), at + len(body))
        body += png
    (ASSETS / "fusionpc.ico").write_bytes(head + body)
    print(f"Wrote fusionpc-256.png and fusionpc.ico ({len(pictures)} sizes) to {ASSETS}")


if __name__ == "__main__":
    main()
