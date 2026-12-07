#!/usr/bin/env bash
# Writes the sample files of spec 022 quickstart §2 (file preview) into <dir>.
# Usage: scripts/preview-samples.sh ~/preview-samples
# Needs: ffmpeg (libx264, aac, libvpx-vp9, libopus, libmp3lame, libwebp), python3.
set -euo pipefail
[ $# -eq 1 ] || { echo "usage: $0 <dir>" >&2; exit 2; }
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
out="$1"
mkdir -p "$out/img" "$out/docs"
cd "$out"
ff() { ffmpeg -hide_banner -loglevel error -y "$@"; }

# Images.
ff -f lavfi -i testsrc2=size=1920x1080 -frames:v 1 shot.png
ff -f lavfi -i testsrc=size=1920x1080 -frames:v 1 shot2.png
ff -f lavfi -i testsrc2=size=1200x800 -frames:v 1 -q:v 3 landscape.jpg
ff -f lavfi -i "testsrc=size=128x128:rate=10" -t 2 spinner.gif
ff -f lavfi -i "color=c=0x3080ff@0.5:s=256x256,format=rgba" -frames:v 1 -c:v libwebp -lossless 1 alpha.webp
ff -f lavfi -i testsrc=size=32x32 -frames:v 1 favicon.ico
ff -f lavfi -i testsrc=size=640x480 -frames:v 1 old.bmp
ff -f lavfi -i "testsrc2=size=800x400" -frames:v 1 img/diagram.png

# Video and audio.
ff -f lavfi -i testsrc2=size=1280x720:rate=30 -f lavfi -i sine=frequency=440:sample_rate=48000 \
   -t 10 -c:v libx264 -pix_fmt yuv420p -c:a aac -b:a 128k -shortest demo.mp4
ff -f lavfi -i testsrc=size=640x360:rate=25 -f lavfi -i sine=frequency=660:sample_rate=48000 \
   -t 5 -c:v libvpx-vp9 -b:v 300k -c:a libopus -shortest clip.webm
ff -f lavfi -i testsrc2=size=300x300 -frames:v 1 cover.png
ff -f lavfi -i sine=frequency=330:sample_rate=44100:duration=6 -i cover.png \
   -map 0:a -map 1:v -c:a libmp3lame -b:a 192k -c:v png -disposition:v attached_pic \
   -id3v2_version 3 -metadata title="Preview tone" -metadata artist="Divider" \
   -metadata album="Samples" -metadata:s:v comment="Cover (front)" song.mp3
rm -f cover.png

# The rest is written by Python: the rotated JPEG, the PNG bomb, documents, tables, PDF.
python3 - "$here" <<'PY'
import os, struct, sys, zlib, shutil, random

here = sys.argv[1]

# portrait.jpg: the landscape JPEG with EXIF Orientation 6 (shown upright as 800 × 1200).
jpg = open("landscape.jpg", "rb").read()
tiff = b"MM\x00\x2a" + struct.pack(">I", 8) + struct.pack(">H", 1)
tiff += struct.pack(">HHII", 0x0112, 3, 1, 6 << 16) + struct.pack(">I", 0)
app1 = b"Exif\x00\x00" + tiff
open("portrait.jpg", "wb").write(jpg[:2] + b"\xff\xe1" + struct.pack(">H", len(app1) + 2) + app1 + jpg[2:])
os.remove("landscape.jpg")

# bomb.png: a 30000 × 30000 header over a few bytes of data.
def chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 30000, 30000, 8, 2, 0, 0, 0))
png += chunk(b"IDAT", zlib.compress(b"\x00" * 64)) + chunk(b"IEND", b"")
open("bomb.png", "wb").write(png)

open("icon.svg", "w").write(
    '<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">'
    '<circle cx="12" cy="12" r="10" fill="none" stroke="#3080ff" stroke-width="2"/>'
    '<path d="M7 12l3 3 7-7" fill="none" stroke="#3080ff" stroke-width="2"/></svg>\n')
open("hostile.svg", "w").write(
    '<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="400" height="200">\n'
    '  <rect x="10" y="10" width="180" height="180" fill="#3080ff"/>\n'
    '  <circle cx="300" cy="100" r="80" fill="#a0a0a0"/>\n'
    '  <image href="file:///C:/Windows/Web/Wallpaper/Windows/img0.jpg" width="400" height="200"/>\n'
    '  <image xlink:href="\\\\attacker\\share\\x.png" width="400" height="200"/>\n'
    '  <image href="http://example.com/tracker.png" width="400" height="200"/>\n'
    '  <image href="/etc/hostname" width="400" height="200"/>\n'
    '</svg>\n')

# A 1 × 1 PNG for the data: picture.
dot = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 2, 0, 0, 0))
dot += chunk(b"IDAT", zlib.compress(b"\x00\x30\x80\xff")) + chunk(b"IEND", b"")
import base64
data_url = "data:image/png;base64," + base64.b64encode(dot).decode()

open("README.md", "w").write(f"""# Preview samples

![build](https://img.shields.io/badge/build-passing-brightgreen) ![dot]({data_url})

A local picture:

![diagram](img/diagram.png)

| Name | Kind | Size |
|---|---|---|
| shot.png | image | 1920 × 1080 |
| paper.pdf | document | 4 pages |

```rust
fn main() {{
    println!("hello from the preview");
}}
```

- [Another document](docs/other.md)
- [A web page](https://example.com)
""")
open("docs/other.md", "w").write("# Other\n\nOpened from a link in README.md. [Back](../README.md)\n")
open("CHANGELOG.md", "w").write("# Changelog\n\n## 1.0.0\n\n- First release.\n")
open("report.html", "w").write("""<!doctype html>
<html><head><title>Report</title>
<link rel="stylesheet" href="https://example.com/style.css">
<style>h1 { color: red; }</style></head>
<body>
<h1 id="title">Quarterly report</h1>
<p>The script below changes this heading in a browser only.</p>
<script>document.getElementById('title').textContent = 'Changed by a script';</script>
<table><tr><th>Quarter</th><th>Amount</th></tr><tr><td>Q1</td><td>1,200</td></tr><tr><td>Q2</td><td>1,450</td></tr></table>
<p><img src="img/diagram.png" alt="Diagram (local)"></p>
<p><img src="https://example.com/remote.png" alt="Remote picture"></p>
<iframe src="https://example.com"></iframe>
<p><a href="javascript:alert(1)">A script link</a> · <a href="docs/other.md">A local link</a></p>
</body></html>
""")

rows = ["Nr;Nazwa;Kwota;Data;Uwagi"]
words = ["Zażółć gęślą jaźń", "Łódź", "Kraków", "Gdańsk", "Źdźbło"]
random.seed(22)
for i in range(1, 41):
    rows.append(f"{i};{words[i % 5]};{random.randint(1, 99999)},{random.randint(0, 99):02d};2024-0{1 + i % 9}-1{i % 10};uwaga {i}")
open("excel-pl.csv", "wb").write(("\r\n".join(rows) + "\r\n").encode("cp1250"))

with open("big.csv", "w") as f:
    f.write("id,name,value,category\n")
    for i in range(500000):
        f.write(f"{i},item {i},{(i * 7919) % 100000},{'abcde'[i % 5]}\n")

# paper.pdf: four text pages.
objs = []
pages = 4
kids = " ".join(f"{3 + 2 * i} 0 R" for i in range(pages))
objs.append("<< /Type /Catalog /Pages 2 0 R >>")
objs.append(f"<< /Type /Pages /Kids [{kids}] /Count {pages} >>")
font = 3 + 2 * pages
for i in range(pages):
    text = f"BT /F1 24 Tf 72 720 Td (Page {i + 1} of the preview sample) Tj ET"
    lines = "".join(f"BT /F1 12 Tf 72 {680 - 18 * k} Td (Line {k + 1}: the quick brown fox jumps over the lazy dog.) Tj ET\n" for k in range(30))
    stream = text + "\n" + lines
    objs.append(f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents {4 + 2 * i} 0 R /Resources << /Font << /F1 {font} 0 R >> >> >>")
    objs.append(f"<< /Length {len(stream)} >>\nstream\n{stream}\nendstream")
objs.append("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
out = bytearray(b"%PDF-1.4\n")
offsets = []
for n, o in enumerate(objs, 1):
    offsets.append(len(out))
    out += f"{n} 0 obj\n{o}\nendobj\n".encode()
xref = len(out)
out += f"xref\n0 {len(objs) + 1}\n0000000000 65535 f \n".encode()
for off in offsets:
    out += f"{off:010d} 00000 n \n".encode()
out += f"trailer\n<< /Size {len(objs) + 1} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode()
open("paper.pdf", "wb").write(out)

shutil.copy(os.path.join(here, "crates/divider-desktop/tests/fixtures/preview/locked.pdf"), "locked.pdf")
open("notes.sh", "w").write("#!/bin/sh\necho 'a script: opens in the editor, never with a system app'\n")
PY
chmod +x notes.sh
echo "Samples written to $out"
