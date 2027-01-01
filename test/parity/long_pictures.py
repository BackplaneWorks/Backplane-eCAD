"""Pictures with more than 32,768 pixels along a side, on a sheet and on a board, against KiCad.

KiCad plots no pictures that lie on a board: there the board must load, and its outline must come out the same.

usage: long_pictures.py CLI KICAD_CLI"""
import base64, os, re, struct, subprocess, sys, tempfile, zlib
from concurrent.futures import ThreadPoolExecutor
CLI, KICAD = sys.argv[1:3]
HOLD = tempfile.TemporaryDirectory(prefix='long-pictures-', dir=os.environ.get('BP_TMP')); R = HOLD.name + '/'
def png(w, h):
    k = lambda t, b: struct.pack('>I', len(b)) + t + b + struct.pack('>I', zlib.crc32(t + b))
    rows = b''.join(b'\0' + bytes((x // 64 + y // 64) * 7 % 256 for x in range(w)) for y in range(h))
    return b'\x89PNG\r\n\x1a\n' + k(b'IHDR', struct.pack('>IIBBBBB', w, h, 8, 0, 0, 0, 0)) + k(b'IDAT', zlib.compress(rows)) + k(b'IEND', b'')
def rows(w, h): b = base64.b64encode(png(w, h)).decode(); return '\n'.join(f'"{b[i:i + 76]}"' for i in range(0, len(b), 76))
ID = '00000000-0000-4000-8000-00000000000'
def sheet(w, h): return f'(kicad_sch (version 20250114) (generator "eeschema") (uuid "{ID}1") (paper "A4") (lib_symbols) (image (at 100 100) (scale 0.05) (uuid "{ID}2") (data {rows(w, h)})))\n'
def board(w, h): return (f'(kicad_pcb (version 20241229) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user))'
                         f' (setup) (net 0 "") (gr_rect (start 20 20) (end 180 180) (stroke (width 0.1) (type default)) (fill no) (layer "Edge.Cuts") (uuid "{ID}1")) (image (at 100 100) (layer "F.SilkS") (scale 0.05) (uuid "{ID}2") (data {rows(w, h)})))\n')
SIZES = [(32000, 20), (32768, 20), (32769, 20), (40000, 20), (20, 32769), (20, 40000), (70000, 2)]
WAYS = [('sch', sheet, ['svg', 'pdf', 'ps']), ('pcb', board, ['svg', 'pdf', 'gerbers'])]
def plain(name, t):
    """What is compared: the pixels and lines of a PDF, the pixels of a PostScript file, all but the dates of the others."""
    if name.endswith('.pdf'):
        out = []
        for m in re.finditer(rb'/Subtype\s*/Image(.*?)stream\r?\n(.*?)\r?\nendstream', t, re.S):
            size = [re.search(rb'/' + n + rb'\s+(\d+)', m[1]) for n in (b'Width', b'Height')]
            out.append(([int(x[1]) for x in size if x], zlib.decompressobj().decompress(m[2])))
        for m in re.finditer(rb'/Filter /FlateDecode >>\s*stream\r?\n', t): out += re.findall(rb'(?m)^.* [Sf]$', zlib.decompressobj().decompress(t[m.end():]))
        return out
    if name.endswith('.ps'): return re.findall(rb'(?m)^[0-9a-fA-F]{20,}\s*$', t)
    return re.sub(rb'(?m)^.*(CreationDate|CREATED|date|G04 ).*$|\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d[+:\d]*', b'', t)
def go(exe, kind, how, name):
    o = f'{R}{"k" if exe == KICAD else "o"}-{name}-{how}'; os.makedirs(o); more = ['--layers', 'F.SilkS,Edge.Cuts'] if kind == 'pcb' else []
    if kind == 'pcb' and how == 'svg': more += ['--mode-multi']
    if kind == 'pcb' and how == 'pdf': more += ['--mode-separate']
    out = o if kind == 'pcb' or how in ('svg', 'ps') else o + '/out.pdf'
    r = subprocess.run([exe, kind, 'export', how, *more, '-o', out, f'{R}{name}.kicad_{kind}'], capture_output=True, text=True, errors='replace', env=dict(os.environ, BLOOD_KICAD_BRIDGE='/nonexistent'), timeout=100)
    made = {}
    for f in sorted(os.listdir(o)):
        made[f] = plain(f, open(f'{o}/{f}', 'rb').read())
    return r.returncode, made
cases = []
for kind, make, ways in WAYS:
    for w, h in SIZES:
        name = f'{kind}-{w}x{h}'; open(f'{R}{name}.kicad_{kind}', 'w').write(make(w, h)); cases += [(kind, how, name) for how in ways]
same = bad = 0
with ThreadPoolExecutor(int(os.environ.get('P', '4'))) as pool:
    for (kind, how, name), (k, o) in zip(cases, pool.map(lambda c: (go(KICAD, *c), go(CLI, *c)), cases)):
        if k == o and k[0] == 0 and any(k[1].values()) and (kind == 'pcb' or all(k[1].values())): same += 1; continue
        bad += 1; print(f'{name} {how}: KiCad {k[0]} {[(f, len(t)) for f, t in k[1].items()]}, ours {o[0]} {[(f, len(t)) for f, t in o[1].items()]}')
print(f'{same} of {len(cases)} the same')
sys.exit(bad > 0)
