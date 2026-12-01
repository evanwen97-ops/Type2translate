"""Generate assets/app.ico using PyQt6 (no Pillow dependency required)."""

from __future__ import annotations

import struct
import sys
from pathlib import Path

from PyQt6.QtCore import QBuffer, QIODevice, Qt
from PyQt6.QtGui import QColor, QFont, QImage, QPainter
from PyQt6.QtWidgets import QApplication


def render_png_bytes(size: int) -> bytes:
    img = QImage(size, size, QImage.Format.Format_ARGB32)
    img.fill(Qt.GlobalColor.transparent)

    painter = QPainter(img)
    painter.setRenderHint(QPainter.RenderHint.Antialiasing)
    margin = max(1, size // 16)
    radius = max(3, size // 5)
    painter.setBrush(QColor("#2563EB"))
    painter.setPen(Qt.PenStyle.NoPen)
    painter.drawRoundedRect(margin, margin, size - margin * 2, size - margin * 2, radius, radius)

    painter.setPen(QColor("#FFFFFF"))
    painter.setFont(QFont("Microsoft YaHei", max(8, int(size * 0.44)), QFont.Weight.Bold))
    painter.drawText(img.rect(), Qt.AlignmentFlag.AlignCenter, "译")
    painter.end()

    buf = QBuffer()
    buf.open(QIODevice.OpenModeFlag.WriteOnly)
    img.save(buf, "PNG")
    return bytes(buf.data())


def build_ico(output_path: Path) -> None:
    sizes = [16, 32, 48, 64, 128, 256]
    images = [(s, render_png_bytes(s)) for s in sizes]

    # ICO header: reserved(2), type=1(2), count(2)
    header = struct.pack("<HHH", 0, 1, len(images))
    entries = bytearray()
    offset = 6 + 16 * len(images)

    for size, png_data in images:
        dim = 0 if size >= 256 else size
        entries.extend(
            struct.pack(
                "<BBBBHHII",
                dim,          # width
                dim,          # height
                0,            # color count
                0,            # reserved
                1,            # planes
                32,           # bit count
                len(png_data),
                offset,
            )
        )
        offset += len(png_data)

    output_path.parent.mkdir(parents=True, exist_ok=True)
    with output_path.open("wb") as f:
        f.write(header)
        f.write(entries)
        for _, png_data in images:
            f.write(png_data)


if __name__ == "__main__":
    app = QApplication(sys.argv)
    out = Path(__file__).resolve().parent.parent / "assets" / "app.ico"
    build_ico(out)
    print(f"Generated icon: {out}")
