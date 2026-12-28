#!/usr/bin/env python3
"""Build the bitmap font packs and fetch the world font."""
from hashlib import sha256
from pathlib import Path
from struct import pack
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parents[1]
FONTS = ROOT / "assets/fonts"
WORLD = FONTS / "world"
FIXTURES = ROOT / "crates/rimedelve_ui/tests/fixtures"
UPSTREAM = "https://raw.githubusercontent.com/JetBrains/JetBrainsMono/v2.304/fonts/ttf/"
WORLD_FONTS = {
    "JetBrainsMono-Regular.ttf": "a0bf60ef0f83c5ed4d7a75d45838548b1f6873372dfac88f71804491898d138f",
}


def write_atomic(path, data):
    temporary = path.with_suffix(path.suffix + ".tmp")
    temporary.write_bytes(data)
    temporary.replace(path)


def world_font(name, digest):
    path = WORLD / name
    if path.is_file() and sha256(path.read_bytes()).hexdigest() == digest:
        return
    request = Request(UPSTREAM + name, headers={"User-Agent": "font-setup"})
    with urlopen(request, timeout=30) as response:
        data = response.read(1024 * 1024)
    if sha256(data).hexdigest() != digest:
        raise ValueError(f"Unexpected SHA-256 for {name}")
    write_atomic(path, data)


def glyph_pack(metrics, glyphs):
    index = bytearray()
    tiles = bytearray()
    for codepoint, width, rows in glyphs:
        index.extend(pack("<IBI", codepoint, width, len(tiles)))
        for cell in range(width):
            pixels = "".join(row[cell * 6:(cell + 1) * 6] for row in rows)
            bits = int(pixels.replace(".", "0").replace("#", "1"), 2)
            tiles.extend(bits.to_bytes(9, "big"))
    return pack("<4sH6BI", b"RDFP", 1, 6, 12, *metrics, len(index) // 9) + index + tiles


def bitmap_pack(source):
    lines = iter(source.read_text(encoding="utf-8").splitlines())
    next(lines)
    metrics = tuple(map(int, next(lines).split()))

    def source_glyphs():
        previous = -1
        for header in lines:
            codepoint, width = map(int, header.split())
            if width not in (1, 2) or codepoint <= previous:
                raise ValueError(f"{source.name}: invalid glyph {codepoint}")
            previous = codepoint
            rows = [next(lines) for _ in range(12)]
            if any(len(row) != 6 * width or set(row) - {".", "#"} for row in rows):
                raise ValueError(f"{source.name}: invalid pixels for glyph {codepoint}")
            yield codepoint, width, rows

    return glyph_pack(metrics, source_glyphs())


def cjk_test_pack():
    samples = (FIXTURES / "xx.txt").read_text(encoding="utf-8")
    samples += (FIXTURES / "cjk-samples.txt").read_text(encoding="utf-8")
    codes = set(range(0x20, 0x7f)) | {0x3000} | set(range(0xff01, 0xff5f))
    codes.update(ord(char) for char in samples if ord(char) > 0x1f)

    def test_glyphs():
        for code in sorted(codes):
            width = 1 if code < 128 or chr(code) in "“”…" else 2
            empty = "." * (6 * width)
            if code in (0x20, 0x3000):
                rows = [empty] * 12
            else:
                edge = "#" * (6 * width)
                side = ".#...." if width == 1 else ".#........#."
                rows = [empty, empty, edge] + [side] * 6 + [edge, empty, empty]
            yield code, width, rows

    return glyph_pack((10, 2, 8, 6), test_glyphs())


def main():
    latin = FONTS / "fusion-pixel-12-latin.pixels"
    packed = bitmap_pack(latin)
    if sha256(packed).hexdigest() != "2db2d23493eb2ccce6bfb5e295a61836d64d377a4f1f8993b54c9ed5568fc428":
        raise ValueError(f"{latin.name}: unexpected SHA-256 of the generated pack")
    write_atomic(latin.with_suffix(".pack"), packed)
    write_atomic(FIXTURES / "cjk-test.pack", cjk_test_pack())
    for name, digest in WORLD_FONTS.items():
        world_font(name, digest)


if __name__ == "__main__":
    main()
