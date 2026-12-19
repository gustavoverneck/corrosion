# Geometria do símbolo do Corrosion (C de palheta). Usada por tools/icon.py e tools/logo_mesh.py.
# Geometria do "C de palheta": silhueta de palheta, traço de espessura constante,
# miolo por deslocamento real (não por escala), cortes radiais na abertura.
import math
from shapely.geometry import Point, Polygon
from shapely.affinity import scale, rotate
from shapely.ops import unary_union

def _arc_circle(p, q, radius, away):
    # círculo de raio dado que passa por p e q, com centro do lado do vértice oposto
    mx, my = (p[0]+q[0])/2, (p[1]+q[1])/2
    dx, dy = q[0]-p[0], q[1]-p[1]; L = math.hypot(dx, dy)
    nx, ny = -dy/L, dx/L
    h = math.sqrt(max(radius**2 - (L/2)**2, 0))
    c1 = (mx+nx*h, my+ny*h); c2 = (mx-nx*h, my-ny*h)
    d = lambda c: math.hypot(c[0]-away[0], c[1]-away[1])
    c = c1 if d(c1) < d(c2) else c2
    return Point(*c).buffer(radius, 512)

def pick(cx=256, top=44, bottom=476, half=196, bulge_top=1.15, bulge_side=1.6, r_shoulder=96, r_tip=30):
    """Palheta clássica: triângulo de lados abaulados, ombros redondos, ponta fechada."""
    A, B, C = (cx-half, top), (cx+half, top), (cx, bottom)
    side = math.hypot(C[0]-A[0], C[1]-A[1])
    g = _arc_circle(A, B, half*2*bulge_top, C).intersection(_arc_circle(A, C, side*bulge_side, B)).intersection(_arc_circle(B, C, side*bulge_side, A))
    big = g.buffer(-r_shoulder, 256).buffer(r_shoulder, 256)
    small = g.buffer(-r_tip, 256).buffer(r_tip, 256)
    lower = Polygon([(0, (top+bottom)/2+40), (512, (top+bottom)/2+40), (512, 600), (0, 600)])
    shape = unary_union([big, small.intersection(lower)])
    # centraliza no quadro de 512
    x0, y0, x1, y1 = shape.bounds
    from shapely.affinity import translate
    return translate(shape, 256-(x0+x1)/2, 256-(y0+y1)/2)

def pick_old(cx=256, top=56, bottom=462, width=372, tip_r=26):
    # palheta = envoltória de um "corpo" elíptico e um círculo na ponta
    body_r = width / 2
    body_cy = top + body_r * 0.92
    body = scale(Point(cx, body_cy).buffer(body_r, 256), 1.0, 0.92)
    tip = Point(cx, bottom - tip_r).buffer(tip_r, 128)
    return unary_union([body, tip]).convex_hull

def c_mark(weight=96, gap_deg=74, gap_dir=-8, soften=6, **kw):
    outer = pick(**kw)
    inner = outer.buffer(-weight, 256)
    band = outer.difference(inner)
    # abertura: cunha a partir do centro do miolo, apontando para a direita
    c = inner.centroid
    a0 = math.radians(gap_dir - gap_deg / 2); a1 = math.radians(gap_dir + gap_deg / 2)
    R = 600
    wedge = Polygon([(c.x, c.y), (c.x + R * math.cos(a0), c.y + R * math.sin(a0)), (c.x + R * math.cos(a1), c.y + R * math.sin(a1))])
    shape = band.difference(wedge)
    if soften:
        shape = shape.buffer(-soften, 64).buffer(soften, 64)
    return shape

def to_path(geom, tol=0.25):
    geom = geom.simplify(tol)
    polys = getattr(geom, 'geoms', [geom])
    out = []
    for p in polys:
        for ring in [p.exterior, *p.interiors]:
            pts = list(ring.coords)
            out.append('M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in pts[:-1]) + 'Z')
    return ''.join(out)

def c_round(r=92, cy_off=-38, cx_off=-4, gap_deg=72, gap_dir=-4, soften=5, **kw):
    """Palheta por fora, miolo redondo no alto, abertura à direita."""
    outer = pick(**kw)
    x0, y0, x1, y1 = outer.bounds
    cx, cy = 256 + cx_off, 256 + cy_off
    counter = Point(cx, cy).buffer(r, 256)
    a0 = math.radians(gap_dir - gap_deg / 2); a1 = math.radians(gap_dir + gap_deg / 2); R = 600
    wedge = Polygon([(cx, cy), (cx + R*math.cos(a0), cy + R*math.sin(a0)), (cx + R*math.cos(a1), cy + R*math.sin(a1))])
    shape = outer.difference(counter).difference(wedge)
    if soften:
        shape = shape.buffer(-soften, 64).buffer(soften, 64)
    return shape
