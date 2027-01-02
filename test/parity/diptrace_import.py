#!/usr/bin/env python3
"""pcb import of DipTrace boards against KiCad: test/parity/diptrace_import.py BLOOD_CLI KICAD_CLI

KiCad's own test boards, and copies of them in which numbers, single bytes or the end are changed at random.
KICAD_REF is KiCad's source, N the number of changed files (60), SEED where to begin, ONLY a pattern of names, P how many run at once.
"""
import glob, os, random, re, shutil, struct, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
REF = os.environ.get('KICAD_REF', HERE + '/../../.ref/Backplane_KiCad')
T = f"{os.environ.get('BP_TMP', '/tmp')}/diptrace-{os.getpid()}/"
N, SEED, ONLY = int(os.environ.get('N', '60')), int(os.environ.get('SEED', '1')), os.environ.get('ONLY', '')
os.makedirs(T)
boards = {os.path.basename(f)[:-4]: open(f, 'rb').read() for f in sorted(glob.glob(REF + '/qa/data/pcbnew/plugins/diptrace/*.dip'))}
if not boards: sys.exit('no boards under ' + REF)

files = []
def put(name, d):
    if re.search(ONLY, name): open(T + name, 'wb').write(d); files.append(T + name)

def int3(v): return struct.pack('>I', v + 1000000)[1:]
def int4(v): return struct.pack('>I', (v + 1000000000) & 0xffffffff)

def spots(d):
    """Where small numbers of three bytes and lengths of four stand."""
    return [m.start() for m in re.finditer(rb'\x0f[\x41-\x43]', d)], [m.start() for m in re.finditer(rb'[\x3a-\x3c][\x00-\xff]{3}', d)]

def layered(d, n):
    """The board with more inner layers of copper, until it has `n`; none for files of the oldest head."""
    def get(p): return int.from_bytes(d[p:p + 3], 'big') - 1000000
    p = 1 + d[0]
    if d[0] == 11: return None
    old = get(p) <= 37
    def past(p): return p + 3 + get(p) if old else p + 2 + 2 * int.from_bytes(d[p:p + 2], 'big')
    p = past(p + 3 + 4 + 3 + 3) + 1 + 16
    p = p + 3 + 9 * get(p) + 1 + 34
    at, p, rows = p, p + 3, []
    for _ in range(get(at)):
        end = past(p + 7) + 14
        rows.append(d[p:end]); p = end
    if len(rows) < 2: return None
    text = lambda t: int3(len(t)) + t.encode() if old else struct.pack('>H', len(t)) + t.encode('utf-16-be')
    more = [rows[0][:1] + int3(100 + i) + rows[0][4:7] + text(f'More {i}') + rows[0][-14:] for i in range(n - len(rows))]
    return d[:at] + int3(n) + rows[0] + b''.join(rows[1:-1] + more) + rows[-1] + d[p:]

if SEED == 1:
    # KiCad has numbers for 64 layers of copper, and never ends on a board with more.
    for k in ('rotate', *sorted(boards)[:3]):
        for n in (4, 31, 32, 33, 34, 63, 64):
            if layered(boards[k], n): put(f'layers_{n}_{k}.dip', layered(boards[k], n))
    for k, d in boards.items(): put(k + '.dip', d)
    # Halves of letters, two low ones, none at all, and a whole letter of two halves.
    halves = {'high': b'\xd8\x01', 'low': b'\xdc\x05', 'pair': b'\xd8\x3d\xde\x00', 'two_low': b'\xdc\x05\xdc\x06', 'two_high': b'\xd8\x05\xd8\x06', 'nil': b'\0\0', 'end': None}
    d = boards['logic_probe']
    for w in ('R16', 'Top', 'SO-16', 'PROBE_DIN', 'Bottom'):
        t = w.encode('utf-16-be'); at = d.index(struct.pack('>H', len(w)) + t) + 2
        for n, x in halves.items():
            # KiCad's report of such a layer ends in an exception.
            if n == 'two_low' and w in ('Top', 'Bottom'): continue
            text = t[:-2] + b'\xd8\x02' if x is None else (x + t)[:len(t)]
            put(f'half_{n}_{w}.dip', d[:at] + text + d[at + len(t):])
            if w == 'PROBE_DIN': put(f'halves_{n}_{w}.dip', (d[:at] + text + d[at + len(t):]).replace('PROBE_AIN'.encode('utf-16-be'), text[:-2] + b'\0X'))
    d = boards['rotate']
    put('short.dip', d[:8]); put('head.dip', d[:60]); put('other.dip', b'\x07DTBOARE' + d[8:]); put('old.dip', b'\x0bDTBOARD1.x7' + d[8:]); put('nil.dip', b'')
r = random.Random(SEED)
known = {k: spots(d) for k, d in boards.items()}
names = sorted(known)
for i in range(N):
    k = names[i % len(names)]
    d, (three, four) = bytearray(boards[k]), known[k]
    # Numbers near the start are rare in so many bytes, so half of the changes go there.
    early = lambda all: r.choice([p for p in all if p < 3000] or all) if r.random() < .5 else r.choice(all)
    for _ in range(r.choice([1, 2, 5, 20, 60])):
        how = r.random()
        if how < .45: p = early(three); d[p:p + 3] = int3(r.choice([-1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 14, 15, 16, 18, 45, 700, 300, -7]))
        elif how < .85: p = early(four); d[p:p + 4] = int4(r.choice([-10000, 0, 1, 1000, 3001, 9999, 10000, 20000, 100003, 314159, 47124, 7853, -15708, 1234567, -500001, 60000000, r.randrange(-200000, 200000)]))
        else: p = r.randrange(8, len(d)); d[p] = r.choice([0, 1, 2, 3, 0x27, 0x41, 0xe9, 255, d[p] ^ 1])
    if r.random() < .08: d = d[:r.randrange(len(d))]
    put(f'{k}-{SEED}-{i}.dip', bytes(d))
if not files: sys.exit('nothing to compare')
bad = subprocess.run([sys.executable, HERE + '/pads_import.py', *sys.argv[1:3], *files], env=dict(os.environ, ONLY='')).returncode
if not bad: shutil.rmtree(T)
sys.exit(bad)
