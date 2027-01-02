#!/usr/bin/env python3
"""Archives of EasyEDA's that are damaged or packed in unusual ways, read with ours and with KiCad: boards and schematics imported, libraries upgraded.

easyeda_archives.py CLI KICAD_CLI      P how many run at once (2), ONLY picks by name, PART=2/4 the second of four parts, FLIPS=40 per archive

Small projects and libraries of the professional edition's second and third version, and boards of the standard edition, also in an
archive in an archive. In each of them one file after another gets a wrong checksum, size, method, place or start, or damaged data; the
list is cut, moved or counted wrongly; and single bytes are changed at random, always the same ones. Compared are exit status, messages
and the files made, without ids and times.
"""
import io, json, os, random, re, resource, struct, subprocess, sys, tempfile, zipfile, zlib
from concurrent.futures import ThreadPoolExecutor

CLI, K = map(os.path.abspath, sys.argv[1:3])
SHOW = int(os.environ.get('SHOW', '420'))
HOLD = tempfile.TemporaryDirectory(prefix='easyeda-archives-', dir=os.environ.get('BP_TMP')); R = HOLD.name + '/'
def rows(*r): return '\n'.join(json.dumps(x) for x in r).encode()

# The second version: one project with a board, a schematic and the parts of both. Its library has the same files.
def pad(n, x, y, shape): return ['PAD', 'p' + n, 0, '', 1, n, x, y, 0, None, shape, [], 0, 0, 0, 1, 0, 2, 2, 0, 0, 0]
def foot(*more): return rows(['DOCTYPE', 'FOOTPRINT', '1.4'], ['CANVAS', 10, 20, 'mm'], *more)
SYM = rows(['DOCTYPE', 'SYMBOL', '1.1'], ['HEAD', {'originX': 0, 'originY': 0, 'version': '2.1', 'maxId': 9}], ['PART', 'A.1', {'BBOX': [-20, -10, 20, 10]}], ['RECT', 'e1', -20, 10, 20, -10, 0, 0, 0, 'st1', 0],
           ['PIN', 'e2', 1, None, -40, 0, 20, 0, None, 0, 0, 1], ['ATTR', 'e3', 'e2', 'NAME', 'IN', False, True, -16, -5, 0, 'st2', 0], ['ATTR', 'e4', 'e2', 'NUMBER', '1', False, True, -25, 0, 0, 'st2', 0])
SHEET = rows(['DOCTYPE', 'SCH', '1.1'], ['HEAD', {'originX': 0, 'originY': 0, 'version': '2.1', 'maxId': 9}], ['COMPONENT', 'c1', 'A.1', 200, 300, 0, 0, {}, 0], ['ATTR', 'a1', 'c1', 'Symbol', 'sa', False, False, None, None, 0, 'st1', 0],
             ['ATTR', 'a2', 'c1', 'Device', 'da', False, False, None, None, 0, 'st1', 0], ['ATTR', 'a3', 'c1', 'Designator', 'U1', False, True, 200, 320, 0, 'st1', 0], ['WIRE', 'w1', [[100, 100, 200, 100]], 'st1', 0])
def label(i, parent, key, value, x=0, y=0): return ['ATTR', i, 0, parent, 3, x, y, key, value, 0, 1, 'default', 45, 6, 0, 0, 3, 0, 0, 0, 0, 0]
BOARD = rows(['DOCTYPE', 'PCB', '1.7'], ['HEAD', {'editorVersion': '2'}], *[['LAYER', n, 'X', t, 3, '#ff0000', 1, '#ff0000', 1] for n, t in ((1, 'Top Layer'), (2, 'Bottom Layer'), (3, 'Top Silkscreen'), (11, 'Outline'))], ['NET', 'GND', '', '', 1, None, 1],
             ['POLY', 'edge', 0, '', 11, 10, [0, 0, 'L', 2000, 0, 2000, -1500, 0, -1500, 0, 0], 0], *[['LINE', f'l{i}', 0, 'GND', 1 + i % 2, 100, -200 - 20 * i, 400.5 + i * i, -200 - 21 * i, 10, 0] for i in range(60)],
             ['COMPONENT', 'c1', 0, 1, 500, -500, 30, {}, 0], label('c1d', 'c1', 'Device', 'da'), label('c1r', 'c1', 'Designator', 'U1', 505, -430), ['PAD_NET', 'c1', '1', 'GND'])
INDEX = {'schematics': {'s1': {'name': 'Main', 'sheets': [{'name': 'P1', 'id': 1, 'uuid': 'u1'}]}}, 'pcbs': {'b1': 'PCB1'}, 'boards': {}, 'config': {}, 'symbols': {'sa': {'title': 'SYM A', 'desc': 'd', 'type': 2}, 'sb': {'title': 'SYM B'}},
         'footprints': {'fa': {'title': 'PART A'}, 'fb': {'title': 'PART B'}}, 'devices': {'da': {'title': 'DEV', 'description': 'told', 'attributes': {'Symbol': 'sa', 'Footprint': 'fa', 'Designator': 'U?', 'Value': '5'}}}}
TWO = [('project.json', json.dumps(INDEX).encode()), ('FOOTPRINT/fa.efoo', foot(pad('1', 0, 50, ['RECT', 40, 60, 0]), pad('2', 100, 0, ['RECT', 40, 60, 50]), ['POLY', 'e1', 0, '', 3, 6, [-50, 100, 'L', 850, 100, 850, -100], 0])),
       ('FOOTPRINT/fb.efoo', foot(pad('1', -40, 0, ['RECT', 40, 40, 0]), pad('2', 40, 0, ['ELLIPSE', 40, 40]))), ('SYMBOL/sa.esym', SYM), ('SYMBOL/sb.esym', SYM), ('PCB/b1.epcb', BOARD), ('SHEET/s1/1.esch', SHEET), ('BLOB/x.eblob', rows(['BLOB', 'q', '', 'data:image/png;base64,AAAA']))]

# The third version: a file with all documents.
def head(kind, uuid): return '{"type":"DOCHEAD"}||' + json.dumps({'docType': kind, 'uuid': uuid}) + '|'
def row(kind, name='', **body): return json.dumps({'type': kind, 'ticket': 1, 'id': name}) + '||' + json.dumps(body) + '|'
def pin(k, x, number, name): return [row('PIN', f'p{k}', partId='A.1', x=x, y=10 * k, length=20, rotation=0, pinShape='NONE'), row('ATTR', f'p{k}n', parentId=f'p{k}', partId='A.1', key='Pin Name', value=name, valueVisible=True), row('ATTR', f'p{k}m', parentId=f'p{k}', partId='A.1', key='Pin Number', value=number, valueVisible=True)]
def symbol(u, t): return [head('SYMBOL', u), row('META', 'META', title=t, docType=2), row('CANVAS', 'CANVAS', originX=0, originY=0), row('PART', 'A.1', title='A.1'), row('RECT', 'r', partId='A.1', dotX1=-20, dotY1=30, dotX2=20, dotY2=-30, strokeWidth=1), *pin(1, -40, '1', 'IN1'), *pin(2, -40, '2', 'IN2')]
def pad3(n, x): return row('PAD', 'pad' + n, layerId=1, num=n, centerX=x, centerY=0, padAngle=0, hole=None, defaultPad={'padType': 'RECT', 'width': 40, 'height': 60, 'radius': 0})
def print_(u, t): return [head('FOOTPRINT', u), row('META', 'META', title=t), row('CANVAS', 'CANVAS', originX=5, originY=7), pad3('1', -50), pad3('2', 50), row('POLY', 'l', layerId=3, width=6, path=[-80, 50, 'L', 80, 50])]
DOCS = '\n'.join(symbol('s1', 'Chip') + print_('f1', 'SOP')).encode()
PAPERS = '\n'.join([head('SCH', 'sc'), row('META', 'META', title='Main'), head('SCH_PAGE', 'pg'), row('META', 'META', title='P1', schematic='sc', zIndex=1), head('PCB', 'b1'), row('META', 'META', title='PCB1'), *[row('LINE', f'l{i}', layerId=1, startX=100, startY=-20 * i, endX=400 + i * i, endY=-20 * i, width=10, netName='') for i in range(40)]]).encode()
INDEX3 = {'devices': {'d1': {'uuid': 'd1', 'title': '10k', 'attributes': {'Symbol': 's1', 'Footprint': 'f1'}}}, 'symbols': {'s1': {'uuid': 's1', 'title': 'Chip'}}, 'footprints': {'f1': {'uuid': 'f1', 'title': 'SOP'}}}
THREE = [('project2.json', b'{}'), ('a.epru', PAPERS), ('b.epru', DOCS)]
SHELF = [('device2.json', json.dumps(INDEX3).encode()), ('lib.elibu', DOCS), ('more.elibu', '\n'.join(symbol('s2', 'Other') + print_('f2', 'DIP')).encode())]

# The standard edition.
PLAIN = json.dumps({'head': {'docType': '3', 'editorVersion': '6'}, 'canvas': 'CA~1000~1000~#000000~yes~#FFFFFF~10~1000~1000~line~0.5~mm~1~45~~0.5~4020~3400~0~none', 'shape': [f'TRACK~1~1~N~4000 {3000 + 10 * i} {4100 + i} {3000 + 10 * i}~gge{i}~0' for i in range(40)],
                    'layers': ['1~TopLayer~#FF0000~true~true~true~', '2~BottomLayer~#0000FF~true~false~true~', '10~BoardOutLine~#FF00FF~true~false~true~'], 'objects': [], 'BBox': {'x': 0, 'y': 0, 'width': 1, 'height': 1}, 'preference': {}, 'DRCRULE': {}, 'netColors': []}).encode()
DRAWN = json.dumps({'head': {'docType': '1', 'editorVersion': '6'}, 'canvas': 'CA~1000~1000~#FFFFFF~yes~#CCCCCC~5~1000~1000~line~5~pixel~5~0~0', 'shape': ['W~10 10 50 10~#008800~1~0~none~gge1~0']}).encode()

def packed(ms, kind=zipfile.ZIP_DEFLATED):
    f = io.BytesIO()
    with zipfile.ZipFile(f, 'w', kind) as w:
        for a, b in ms: w.writestr(zipfile.ZipInfo(a), b, kind)
    return f.getvalue()
def behind(ms, mark):
    """The sums of every file stand behind it."""
    out, lists = b'', b''
    for n, t in ms:
        c = zlib.compressobj(9, zlib.DEFLATED, -15); p = c.compress(t) + c.flush(); at = len(out); sums = struct.pack('<III', zlib.crc32(t), len(p), len(t))
        out += struct.pack('<IHHHIIIIHH', 0x04034b50, 20, 8, 8, 0, 0, 0, 0, len(n), 0) + n.encode() + p + (b'PK\x07\x08' if mark else b'') + sums
        lists += struct.pack('<IHHHHI', 0x02014b50, 20, 20, 8, 8, 0) + sums + struct.pack('<HHHHHII', len(n), 0, 0, 0, 0, 0, at) + n.encode()
    return out + lists + struct.pack('<IHHHHIIH', 0x06054b50, 0, 0, len(ms), len(ms), len(lists), len(out), 0)
def listed(b):
    """Where the list has each file, its name, and where the file starts."""
    at, n = struct.unpack_from('<I', b, b.rfind(b'PK\x05\x06') + 16)[0], struct.unpack_from('<H', b, b.rfind(b'PK\x05\x06') + 10)[0]
    for _ in range(n):
        size, more, note = struct.unpack_from('<HHH', b, at + 28)
        yield at, bytes(b[at + 46:at + 46 + size]).decode('latin1'), struct.unpack_from('<I', b, at + 42)[0]
        at += 46 + size + more + note
def damaged(ms, tag, flips):
    base = packed(ms); yield 'plain', base
    yield 'stored', packed(ms, zipfile.ZIP_STORED); yield 'bzip', packed(ms, zipfile.ZIP_BZIP2); yield 'behind', behind(ms, True); yield 'behind_bare', behind(ms, False)
    yield 'name', packed(ms + [('odd/\xe9\xe8.txt', b'x')]); yield 'latin', packed(ms + [('odd/\xe9\xe8.txt', b'x')]).replace('\xe9\xe8'.encode(), b'\xe9\xe8zz')
    yield 'folder', packed([('empty/', b'')] + [('./' + a if i % 2 else '/' + a, b) for i, (a, b) in enumerate(ms)])
    e = base.rfind(b'PK\x05\x06')
    def put(b, *pairs):
        b = bytearray(b)
        for at, fmt, v in pairs: struct.pack_into(fmt, b, at, v)
        return bytes(b)
    yield 'count_more', put(base, (e + 10, '<H', 99)); yield 'count_less', put(base, (e + 10, '<H', 1)); yield 'count_none', put(base, (e + 8, '<H', 0), (e + 10, '<H', 0)); yield 'list_lost', put(base, (e + 16, '<I', 5)); yield 'list_far', put(base, (e + 16, '<I', 0x7fffffff), (e + 12, '<I', 3))
    yield 'comment', base[:-2] + struct.pack('<H', 5) + b'hello'; yield 'comment_cut', base[:-2] + struct.pack('<H', 9) + b'hello'; yield 'front', b'in front' + base; yield 'tail', base + b'xx'; yield 'cut', base[:len(base) // 2]; yield 'nolist', base[:e]; yield 'endonly', base[e:]; yield 'void', b''; yield 'few', b'PK\x05\x06'; yield 'no', b'no archive at all, but text'
    raw = packed(ms, zipfile.ZIP_STORED)
    for (at, n, start), (at2, _, start2) in zip(listed(base), listed(raw)):
        t, size = re.sub(r'\W', '_', n), struct.unpack_from('<I', base, at + 20)[0]; data = start + 30 + len(n)
        yield 'crypt_' + t, put(base, (at + 8, '<H', 1), (start + 6, '<H', 1)); yield 'method_' + t, put(base, (at + 10, '<H', 99), (start + 8, '<H', 99)); yield 'crc_' + t, put(base, (at + 16, '<I', 1234), (start + 14, '<I', 1234)); yield 'crc_listed_' + t, put(base, (at + 16, '<I', 1234))
        yield 'short_' + t, put(base, (at + 24, '<I', 20), (start + 22, '<I', 20)); yield 'long_' + t, put(base, (at + 24, '<I', 999999), (start + 22, '<I', 999999)); yield 'packed_' + t, put(base, (at + 20, '<I', size // 2), (start + 18, '<I', size // 2)); yield 'packed_more_' + t, put(base, (at + 20, '<I', size + 90), (start + 18, '<I', size + 90))
        yield 'packed_none_' + t, put(base, (at + 20, '<I', 0), (start + 18, '<I', 0)); yield 'place_' + t, put(base, (at + 42, '<I', len(base) - 40)); yield 'sign_' + t, put(base, (start, '<I', 0)); yield 'entry_' + t, put(base, (at, '<I', 0)); yield 'extra_' + t, put(base, (at + 30, '<H', 60000)); yield 'start_name_' + t, put(base, (start + 26, '<H', 60000))
        yield 'stored_crc_' + t, put(raw, (at2 + 16, '<I', 7), (start2 + 14, '<I', 7)); yield 'stored_long_' + t, put(raw, (at2 + 24, '<I', 999999), (start2 + 22, '<I', 999999)); yield 'stored_short_' + t, put(raw, (at2 + 24, '<I', 20), (start2 + 22, '<I', 20))
        for i, where in enumerate((0, 2, size // 3, size // 2, size - 2)): yield f'hurt{i}_{t}', put(base, (data + where, '<B', base[data + where] ^ 0x55))
    r = random.Random(tag)
    for i in range(flips):
        b = bytearray(base)
        for _ in range(1 + i % 3): b[r.randrange(len(b))] = r.randrange(256)
        yield f'flip{i}', bytes(b)

FLIPS = int(os.environ.get('FLIPS', '40'))
PCB, SCH, FP, SY = ['pcb', 'import'], ['sch', 'import'], ['fp', 'upgrade'], ['sym', 'upgrade']
BASES = {'two.epro': (TWO, [PCB, SCH]), 'two.zip': (TWO, [PCB, SCH, FP]), 'two.elibz': (TWO[:5], [FP, SY]), 'three.epro2': (THREE, [PCB, SCH]), 'three.zip': (THREE, [PCB, SCH]), 'shelf.elibz2': (SHELF, [FP, SY]),
         'plain.zip': ([('read.txt', b'x'), ('a.json', DRAWN), ('b.json', PLAIN)], [PCB]), 'drawn.zip': ([('read.txt', b'x'), ('b.json', PLAIN), ('a.json', DRAWN)], [SCH + ['--format', 'easyeda']])}
cases = []
for name, (ms, how) in BASES.items():
    stem, end = name.split('.')
    for what, data in damaged(ms, name, FLIPS):
        path = f'{R}{stem}-{what}.{end}'; open(path, 'wb').write(data)
        cases += [(path, h) for h in how]
# An archive in an archive is read from its front.
for what, data in damaged([('read.txt', b'x'), ('b.json', PLAIN)], 'inner', FLIPS):
    for n, ms in (('in', [('in.zip', data)]), ('in_then', [('in.zip', data), ('b.json', PLAIN)])):
        path = f'{R}{n}-{what}.zip'; open(path, 'wb').write(packed(ms)); cases.append((path, PCB))
for what, data in damaged([('in.zip', packed([('read.txt', b'x'), ('b.json', PLAIN)])), ('b.json', PLAIN)], 'outer', FLIPS): path = f'{R}out-{what}.zip'; open(path, 'wb').write(data); cases.append((path, PCB))

def clean(t, o): return re.sub(r'(?m)^\d{1,2}:\d\d:\d\d(?: [AP]M)?: |\((?:uuid|tedit) "[^"]*"\)|[0-9a-f]{8}-[0-9a-f-]{27}|\(generator[^)]*\)', '', t.replace(o, 'OUT'))
def capped(): resource.setrlimit(resource.RLIMIT_AS, (3 << 30, 3 << 30))
def go(exe, case):
    path, how = case; o = f'{R}{"k" if exe == K else "o"}-{os.path.basename(path)}-{how[0]}'; os.makedirs(o)
    out = o + {'pcb': '/out.kicad_pcb', 'sch': '/out.kicad_sch', 'fp': '/out.pretty', 'sym': '/out.kicad_sym'}[how[0]]
    try: r = subprocess.run([exe, *how, path, '-o', out], capture_output=True, text=True, errors='replace', cwd=R, env=dict(os.environ, BLOOD_KICAD_BRIDGE='/nonexistent'), timeout=60, preexec_fn=capped)
    except subprocess.TimeoutExpired: return 'time', '', '', {}
    made = {}
    for at, _, fs in os.walk(o):
        for f in fs: made[os.path.relpath(os.path.join(at, f), o)] = sorted(clean(open(os.path.join(at, f), errors='replace').read(), o).split('\n'))
    return r.returncode, clean(r.stdout, o), clean(r.stderr, o), made
some, of = map(int, os.environ.get('PART', '1/1').split('/'))
shown = lambda c: os.path.basename(c[0]) + ' ' + c[1][0]
cases = [c for i, c in enumerate(cases) if re.search(os.environ.get('ONLY', ''), shown(c))][some - 1::of]
same = left = bad = stuck = 0
with ThreadPoolExecutor(int(os.environ.get('P', '2'))) as pool:
    for c, (k, o) in zip(cases, pool.map(lambda c: (go(K, c), go(CLI, c)), cases)):
        if k == o or k[0] in (-11, -6) and o[0] in (2, 3): same += 1
        # A reader that waits for a character without end is none to compare with. Ours says that the text is not UTF-8.
        elif k[0] in ('time', -9) or 'bad_alloc' in k[2] or 'ut of memory' in k[2] + k[1]: stuck += 1; print(f'{shown(c)}: KiCad does not end; ours {o[0]} {o[2][-90:]!r}')
        elif o[0] == 254 or '/nonexistent' in o[1] + o[2]: left += 1; print(f'{shown(c)}: left to KiCad, {k[0]} {(k[1] + k[2])[-200:]!r}')
        else:
            bad += 1; where = 'status' if k[0] != o[0] else 'messages' if k[1:3] != o[1:3] else 'files ' + str([f for f in sorted({*k[3], *o[3]}) if k[3].get(f) != o[3].get(f)])
            print(f'{shown(c)}: DIFFERS in {where}\n  KiCad {k[0]} {(k[1] + k[2])[-SHOW:]!r} {list(k[3])}\n  ours  {o[0]} {(o[1] + o[2])[-SHOW:]!r} {list(o[3])}')
print(f'{same} of {len(cases)} the same, {left} left to KiCad, {stuck} on which KiCad does not end')
sys.exit(left + bad > 0)
