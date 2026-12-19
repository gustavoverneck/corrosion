# Gera src/logo_mesh.rs: o símbolo do Corrosion em triângulos, para o egui desenhar.
# uso: python tools/logo_mesh.py
import os, sys
sys.path.insert(0, os.path.dirname(__file__))
import shapely
from logo_geom import c_round

g = c_round(r=96, cy_off=-34).simplify(0.6)
tris = shapely.constrained_delaunay_triangles(g)
verts, index, idx = [], [], {}
def vid(x, y):
    k = (round(x, 1), round(y, 1))
    if k not in idx:
        idx[k] = len(verts); verts.append(k)
    return idx[k]
for t in tris.geoms:
    pts = list(t.exterior.coords)[:3]
    index += [vid(*p) for p in pts]
out = os.path.join(os.path.dirname(__file__), '..', 'src', 'logo_mesh.rs')
with open(out, 'w') as f:
    f.write('// Gerado por tools/logo_mesh.py: não editar à mão.\n')
    f.write('// O símbolo do Corrosion (C de palheta) num quadro de 512 × 512, em triângulos.\n\n')
    f.write(f'pub const VERTS: [[f32; 2]; {len(verts)}] = [\n')
    for x, y in verts:
        f.write(f'    [{x:.1f}, {y:.1f}],\n')
    f.write('];\n\n')
    f.write(f'pub const INDICES: [u32; {len(index)}] = [\n')
    for i in range(0, len(index), 24):
        f.write('    ' + ', '.join(map(str, index[i:i+24])) + ',\n')
    f.write('];\n')
print(len(verts), 'vértices,', len(index)//3, 'triângulos')
