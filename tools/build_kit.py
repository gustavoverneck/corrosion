"""Prepara as amostras de bateria do Corrosion a partir dos kits CC0 da Karoryfer.

Fontes: clones de github.com/sfzinstruments/karoryfer.unruly-drums e
karoryfer.gogodze-phu-vol-ii em /tmp/drums. Rodar a partir da raiz do repositório.
Saída: assets/drums/<kit>/<inst>_<camada>_<rep>.flac (mono, 44,1 kHz, 16 bits)
e src/drums_data.rs com a tabela de include_bytes!.
"""
import json, os
import numpy as np
import soundfile as sf

OUT = "assets/drums"
UNRULY = "/tmp/drums/unruly-drums"
GOG = "/tmp/drums/gogodze-phu-vol-ii"
SR = 44100

# Índices iguais aos de src/rhythm.rs
INST = {"Bumbo": 0, "Caixa": 1, "Aro": 2, "Palmas": 3, "Chimbal fechado": 4, "Chimbal aberto": 5, "Condução": 6, "Prato": 7, "Tom": 8, "Surdo": 9}
# Duração máxima (s), com fade no último trecho
LEN = {"Bumbo": 0.9, "Caixa": 0.9, "Aro": 0.4, "Chimbal fechado": 0.35, "Chimbal aberto": 1.4, "Condução": 2.4, "Prato": 2.8, "Tom": 1.3, "Surdo": 1.6}
# Nível de cada instrumento na mixagem (RMS dos primeiros 250 ms da camada mais forte, em dBFS)
LOUD = {"Bumbo": -13.0, "Caixa": -13.0, "Aro": -19.0, "Chimbal fechado": -22.0, "Chimbal aberto": -21.0, "Condução": -24.0, "Prato": -20.0, "Tom": -15.0, "Surdo": -15.0}
# Pratos longos: só uma repetição (economiza espaço; a variação neles é pouco audível)
ONE_RR = {"Condução", "Prato", "Chimbal aberto"}

# Kits: índice no app, pasta, fontes por instrumento
KITS = [
    (0, "acustica", "unruly", "baquetas"),
    (3, "vassourinha", "unruly", "vassouras"),
    (2, "vintage", "gogodze", None),
]


def load_mix(repo, parts):
    sig = None
    for path, gain in parts:
        p = os.path.join(repo, path)
        if not os.path.exists(p):
            return None
        x, sr = sf.read(p, dtype="float32", always_2d=True)
        assert sr == SR, (p, sr)
        x = x.mean(axis=1) * gain
        if sig is None:
            sig = x
        else:
            n = max(len(sig), len(x))
            sig = np.pad(sig, (0, n - len(sig))) + np.pad(x, (0, n - len(x)))
    return sig


def trim(x, seconds):
    # Corta o silêncio inicial (−50 dB abaixo do pico), mantendo 1 ms antes do ataque.
    thr = np.abs(x).max() * 10 ** (-50 / 20)
    start = max(0, int(np.argmax(np.abs(x) > thr)) - SR // 1000)
    x = x[start : start + int(seconds * SR)].copy()
    fade = int(len(x) * 0.25)
    if fade > 0:
        x[-fade:] *= np.linspace(1.0, 0.0, fade) ** 2
    return x


def lofi(x):
    """Caráter de gravação antiga para os pratos emprestados no kit Vintage."""
    from numpy.fft import rfft, irfft
    n = len(x)
    X = rfft(x)
    f = np.fft.rfftfreq(n, 1 / SR)
    X *= 1.0 / np.sqrt(1 + (f / 5500.0) ** 6)  # passa-baixas suave
    X *= 1.0 / np.sqrt(1 + (300.0 / np.maximum(f, 1)) ** 2)  # tira graves
    y = irfft(X, n)
    y = np.tanh(y * 2.5) / 2.5  # saturação de fita
    q = 2 ** 9  # ~10 bits
    return np.round(y * q) / q


def rms_db(x):
    seg = x[: int(0.25 * SR)]
    return 20 * np.log10(np.sqrt(np.mean(seg ** 2)) + 1e-12)


def build():
    uplan = json.load(open("tools/unruly_plan.json"))
    gplan = json.load(open("tools/gogodze_plan.json"))
    table = []
    total = 0
    for kit_idx, folder, source, variant in KITS:
        os.makedirs(f"{OUT}/{folder}", exist_ok=True)
        if source == "unruly":
            plan = {k: (UNRULY, v, False) for k, v in uplan[variant].items()}
        else:
            plan = {k: (GOG, v, False) for k, v in gplan.items()}
            # Pratos do Unruly, com caráter lo-fi
            for k in ("Condução", "Prato"):
                plan[k] = (UNRULY, uplan["baquetas"][k], True)
        for inst, (repo, layers, make_lofi) in plan.items():
            sigs = []
            for li, layer in enumerate(layers):
                rrs = layer["rr"][:1] if inst in ONE_RR else layer["rr"]
                row = []
                for parts in rrs:
                    x = load_mix(repo, parts)
                    if x is None:
                        continue
                    x = trim(x, LEN[inst])
                    if make_lofi:
                        x = lofi(x)
                    row.append(x)
                sigs.append(row)
            # Ganho único por instrumento (preserva a diferença entre intensidades)
            loud = max(rms_db(x) for row in sigs for x in row)
            g = 10 ** ((LOUD[inst] - loud) / 20)
            peak = max(np.abs(x).max() for row in sigs for x in row) * g
            if peak > 0.97:
                g *= 0.97 / peak
            for li, row in enumerate(sigs):
                for ri, x in enumerate(row):
                    name = f"{folder}/{INST[inst]}_{li}_{ri}.flac"
                    sf.write(f"{OUT}/{name}", (x * g).astype(np.float32), SR, subtype="PCM_16", format="FLAC")
                    total += os.path.getsize(f"{OUT}/{name}")
                    table.append((kit_idx, INST[inst], li, ri, name))
            print(f"{folder:12s} {inst:16s} camadas={len(sigs)} reps={[len(r) for r in sigs]} ganho={20*np.log10(g):+.1f} dB")
    print(f"total: {total/1e6:.2f} MB em {len(table)} arquivos")
    lines = [
        "#![allow(dead_code)]",
        "// Gerado por drumkit_build/build_kit.py — não editar à mão.",
        "// Amostras: Unruly Drums e Gogodze Phu Vol II, de Karoryfer Samples (CC0 1.0).",
        "",
        "pub struct SampleFile {",
        "    pub kit: u8,",
        "    pub inst: u8,",
        "    pub layer: u8,",
        "    pub rr: u8,",
        "    pub data: &'static [u8],",
        "}",
        "",
        "pub static FILES: &[SampleFile] = &[",
    ]
    for k, i, l, r, name in table:
        lines.append(f'    SampleFile {{ kit: {k}, inst: {i}, layer: {l}, rr: {r}, data: include_bytes!("../assets/drums/{name}") }},')
    lines.append("];")
    open("src/drums_data.rs", "w").write("\n".join(lines) + "\n")


if __name__ == "__main__":
    build()
