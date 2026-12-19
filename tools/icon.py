# Gera os ícones do Corrosion a partir do símbolo (C de palheta, tools/logo_geom.py):
# Android (android/res/mipmap-*) e Windows/janela (assets/icon).
# uso: python tools/icon.py android/res assets/icon
import os, sys
sys.path.insert(0, os.path.dirname(__file__))
import cairocffi as cairo
from logo_geom import c_round

TILE = (0xE8, 0x69, 0x2E)   # laranja do tema Ferrugem (o padrão)
MARK = (0x17, 0x18, 0x1A)
SHAPE = c_round(r=96, cy_off=-34)

def rgb(c): return tuple(v / 255 for v in c)

def draw(size, path):
    s = cairo.ImageSurface(cairo.FORMAT_ARGB32, size, size)
    c = cairo.Context(s); c.scale(size / 512, size / 512)
    # placa arredondada (cantos de ícone de app)
    x = y = 16; w = 480; r = 108
    import math
    c.new_sub_path()
    c.arc(x + w - r, y + r, r, -math.pi / 2, 0); c.arc(x + w - r, y + w - r, r, 0, math.pi / 2)
    c.arc(x + r, y + w - r, r, math.pi / 2, math.pi); c.arc(x + r, y + r, r, math.pi, 1.5 * math.pi); c.close_path()
    c.set_source_rgb(*rgb(TILE)); c.fill()
    # símbolo a 74% da placa, centralizado
    c.translate(256, 256); c.scale(0.74, 0.74); c.translate(-256, -256)
    polys = getattr(SHAPE, 'geoms', [SHAPE])
    for p in polys:
        for ring in [p.exterior, *p.interiors]:
            pts = list(ring.coords)
            c.move_to(*pts[0])
            for q in pts[1:]: c.line_to(*q)
            c.close_path()
    c.set_fill_rule(cairo.FILL_RULE_EVEN_ODD)
    c.set_source_rgb(*rgb(MARK)); c.fill()
    s.write_to_png(path)

out = sys.argv[1]
for name, size in [('mdpi', 48), ('hdpi', 72), ('xhdpi', 96), ('xxhdpi', 144), ('xxxhdpi', 192)]:
    d = os.path.join(out, f'mipmap-{name}'); os.makedirs(d, exist_ok=True)
    draw(size, os.path.join(d, 'ic_launcher.png'))

if len(sys.argv) > 2:
    from PIL import Image
    win = sys.argv[2]
    os.makedirs(win, exist_ok=True)
    draw(256, os.path.join(win, 'corrosion-256.png'))
    imgs = []
    for size in (16, 24, 32, 48, 64, 128, 256):
        p = os.path.join(win, f'_tmp{size}.png'); draw(size, p); imgs.append(Image.open(p).copy()); os.remove(p)
    imgs[-1].save(os.path.join(win, 'corrosion.ico'), sizes=[i.size for i in imgs], append_images=imgs[:-1])
