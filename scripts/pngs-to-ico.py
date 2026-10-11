#!/usr/bin/env python3
"""把若干 PNG 合成为一个 Windows .ico 文件。

用法：
    python3 scripts/pngs-to-ico.py out.ico 16.png 32.png ... 256.png

每个 PNG 都会以「PNG 压缩条目」的方式内嵌进 ICO（Vista+ 支持），
无需 PIL / ImageMagick 等外部依赖，仅用标准库。
"""
import struct
import sys
from pathlib import Path


def build_ico(pngs: list[Path]) -> bytes:
    count = len(pngs)
    # ICONDIR (6 bytes) + ICONDIRENTRY * count (16 bytes each)
    header = struct.pack("<HHH", 0, 1, count)
    entries = bytearray()
    images = bytearray()
    offset = len(header) + 16 * count
    for png in pngs:
        data = png.read_bytes()
        width, height = struct.unpack(">II", data[16:24])  # IHDR 宽高
        w = 0 if width >= 256 else width
        h = 0 if height >= 256 else height
        entries += struct.pack(
            "<BBBBHHII", w, h, 0, 0, 1, 32, len(data), offset
        )
        images += data
        offset += len(data)
    return bytes(header) + bytes(entries) + bytes(images)


def main(argv: list[str]) -> int:
    if len(argv) < 3:
        print(__doc__)
        return 2
    out = Path(argv[1])
    pngs = [Path(p) for p in argv[2:]]
    missing = [str(p) for p in pngs if not p.is_file()]
    if missing:
        print(f"缺少输入文件: {', '.join(missing)}", file=sys.stderr)
        return 1
    out.write_bytes(build_ico(pngs))
    print(f"已生成 {out} ({len(pngs)} 个尺寸)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
