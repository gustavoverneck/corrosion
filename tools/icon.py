import cairocffi as cairo, math, os, sys
# uso: python tools/icon.py android/res [assets/icon]
out = sys.argv[1]
def hexc(h): return tuple(int(h[i:i+2],16)/255 for i in (1,3,5))
def draw(size, path):
    s = cairo.ImageSurface(cairo.FORMAT_ARGB32, size, size)
    c = cairo.Context(s); c.scale(size/512, size/512)
    # chapa arredondada
    r=112; x=y=16; w=h=480
    c.new_sub_path()
    c.arc(x+w-r, y+r, r, -math.pi/2, 0); c.arc(x+w-r, y+h-r, r, 0, math.pi/2)
    c.arc(x+r, y+h-r, r, math.pi/2, math.pi); c.arc(x+r, y+r, r, math.pi, 1.5*math.pi); c.close_path()
    g = cairo.LinearGradient(0,16,0,496); g.add_color_stop_rgb(0,*hexc('#2C343A')); g.add_color_stop_rgb(1,*hexc('#1B2024'))
    c.set_source(g); c.fill_preserve()
    c.set_source_rgb(*hexc('#3B454C')); c.set_line_width(8); c.stroke()
    # "C" em azinhavre: arco de medidor aberto à direita
    cx=cy=256; R=150
    c.set_line_cap(cairo.LINE_CAP_ROUND)
    c.set_source_rgb(*hexc('#15191C')); c.set_line_width(84)
    c.arc(cx, cy, R, math.radians(40), math.radians(320)); c.stroke()
    c.set_source_rgb(*hexc('#5DB7A4')); c.set_line_width(64)
    c.arc(cx, cy, R, math.radians(40), math.radians(320)); c.stroke()
    # marcas de escala dentro do arco
    c.set_source_rgb(*hexc('#8E989E')); c.set_line_width(10)
    for a in range(60, 301, 40):
        t=math.radians(a); c.move_to(cx+82*math.cos(t), cy+82*math.sin(t)); c.line_to(cx+100*math.cos(t), cy+100*math.sin(t)); c.stroke()
    # ponteiro de latão
    t=math.radians(-40)
    c.set_source_rgb(*hexc('#C9A24A')); c.set_line_width(22)
    c.move_to(cx, cy); c.line_to(cx+120*math.cos(t), cy+120*math.sin(t)); c.stroke()
    c.arc(cx, cy, 30, 0, 2*math.pi); c.fill()
    s.write_to_png(path)
# Android: ícones por densidade.
for name, size in [('mdpi',48),('hdpi',72),('xhdpi',96),('xxhdpi',144),('xxxhdpi',192)]:
    d=os.path.join(out, f'mipmap-{name}'); os.makedirs(d, exist_ok=True)
    draw(size, os.path.join(d,'ic_launcher.png'))

# Windows: .ico com vários tamanhos e o PNG da janela.
if len(sys.argv) > 2:
    from PIL import Image
    win = sys.argv[2]
    os.makedirs(win, exist_ok=True)
    draw(256, os.path.join(win, 'corrosion-256.png'))
    imgs = []
    for size in (16, 24, 32, 48, 64, 128, 256):
        p = os.path.join(win, f'_tmp{size}.png'); draw(size, p); imgs.append(Image.open(p).copy()); os.remove(p)
    imgs[-1].save(os.path.join(win, 'corrosion.ico'), sizes=[i.size for i in imgs], append_images=imgs[:-1])
