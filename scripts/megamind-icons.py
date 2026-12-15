# /// script
# requires-python = ">=3.10"
# dependencies = ["pillow==13.0.0", "resvg-py==0.5.0"]
# ///
"""Rebuild the desktop icons from Fila. Run: uv run scripts/megamind-icons.py"""

import io
import xml.etree.ElementTree as ET
from pathlib import Path

import resvg_py
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
SYMBOLS = ROOT / 'megamind/brand/bloco/simbolo'
ICONS = ROOT / 'assets/icons'


def symbol(name):
    # Each master is a single compound path in the same 448-unit coordinate space.
    root = ET.parse(SYMBOLS / f'{name}.svg').getroot()
    assert root.get('viewBox') == '0 0 448 448'
    path, = root.findall('{*}path')
    return path.attrib['d']


def tile(path, scale, inset):
    # Keep the desktop's mask and transparent margins. In-app images are
    # clipped by the frame, so their background runs all the way to the edge.
    bg = ('x="100" y="100" width="824" height="824" rx="185" stroke="#414144" stroke-width="4"'
          if inset else 'width="1024" height="1024"')
    return f'''<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024" role="img" aria-label="Megamind — Fila">
  <rect {bg} fill="#0b0b0c"/>
  <path fill="#fff" transform="translate(512 512) scale({scale}) translate(-219 -224)" d="{path}"/>
</svg>
'''


def render(svg):
    return Image.open(io.BytesIO(resvg_py.svg_to_bytes(svg_string=svg))).convert('RGBA')


def main():
    compact = symbol('fila-compacto')
    medium = symbol('fila-medio')
    full = symbol('bloco-branco')
    svg = tile(full, 1.62, True)
    (ICONS / 'herdr-ui-icon-clean.svg').write_text(svg, encoding='utf-8', newline='\n')
    master = render(svg)
    master.save(ICONS / 'herdr-ui-icon-clean.png')

    # Avoid aliasing the 33 scanlines into gray at Dock and taskbar sizes.
    small = render(tile(compact, 1.76, True))
    mid = render(tile(medium, 1.7, True))
    frames = {size: source.resize((size, size), Image.Resampling.LANCZOS)
              for source, sizes in [(small, (16, 32)), (mid, (48, 64)), (master, (128, 256, 512))]
              for size in sizes}
    master.save(ICONS / 'Megamind.icns', append_images=list(frames.values()))
    master.save(ICONS / 'herdr-app.ico', append_images=list(frames.values()),
                sizes=[(s, s) for s in frames if s <= 256])

    sidebar = f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 448 448" width="448" height="448" fill="currentColor">
  <path d="{compact}"/>
</svg>
'''
    (ROOT / 'defaults/mods/sheet-side/megamind.svg').write_text(sidebar, encoding='utf-8', newline='\n')
    badge = render(tile(compact, 2.05, False)).resize((160, 160), Image.Resampling.LANCZOS)
    badge.save(ROOT / 'defaults/frame/welcome/herdr.png')
    badge.save(ROOT / 'megamind/mods/mm-projects/megamind.png')
    print('Icons generated. Run scripts/megamind-sync to refresh defaults/mods/mm-projects.')


if __name__ == '__main__':
    main()
