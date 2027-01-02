#!/usr/bin/env python3
"""`sch import` of small EasyEDA Pro projects with one value of one record changed, with ours and with KiCad.

sch_easyedapro_sweep.py CLI KICAD_CLI      P how many run at once (3), ONLY picks by name, PART=2/4 the second of four parts,
                                           ANSWERS a folder that keeps what KiCad said, BP_TMP where the files go

Every record a sheet and a symbol can have, of the second and the third version, has each of its values in turn replaced by
odd ones or left out. Compared are exit status, messages and the files made, without their ids and the order of their lines.
Where KiCad crashes ours has to end with exit 3.
"""
import base64, copy, hashlib, json, os, re, subprocess, sys, tempfile, zipfile
from concurrent.futures import ThreadPoolExecutor

CLI, K = map(os.path.abspath, sys.argv[1:3])
HOLD = tempfile.TemporaryDirectory(prefix='sch-easyedapro-sweep-', dir=os.environ.get('BP_TMP')); R = HOLD.name + '/'
KEPT = os.environ.get('ANSWERS')
SVG = base64.b64encode(b'<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10" fill="#f00"/></svg>').decode()
PNG = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=='

# The second version: a list for each record.
SYM = [['DOCTYPE', 'SYMBOL', '1.1'], ['HEAD', {'originX': 0, 'originY': 0, 'version': '2.1', 'maxId': 9, 'symbolType': 2}], ['LINESTYLE', 'st1', '#ff0000', 1, '#00ff00', 2], ['FONTSTYLE', 'st2', '#0000ff', '#00ffff', 'Arial', 9, 1, 1, 1, 0, 1, 2],
       ['PART', 'A.1', {'BBOX': [-20, -10, 20, 10]}], ['RECT', 'e1', -20, 10, 20, -10, 1, 1, 0, 'st1', 0], ['CIRCLE', 'e5', 3, 4, 2, 'st1', 0], ['ARC', 'e6', -9, -5, -5, -1, -1, -5, 'st1', 0],
       ['BEZIER', 'e7', [0, 0, 5, 5, 10, 5, 15, 0], 'st1', 0], ['POLY', 'e8', [-2, 8, -2, -8, 4, 4], 1, 'st1', 0], ['TEXT', 'e9', 3, 15, 90, 'word', 'st2', 0], ['OBJ', 'e10', 'n', 10, 5, 30, 20, 0, 0, 'data:image/png;base64,' + PNG, 0],
       ['PIN', 'e2', 1, 2, -40, 0, 20, 0, '#ff00ff', 1, 1, 1], ['ATTR', 'e3', 'e2', 'NAME', 'IN', False, True, -16, -5, 0, 'st2', 0], ['ATTR', 'e4', 'e2', 'NUMBER', '1', False, True, -25, 0, 0, 'st2', 0],
       ['ATTR', 'e11', 'e2', 'Pin Type', 'IN', False, False, 0, 0, 0, 'st2', 0], ['ATTR', 'e12', '', 'Designator', 'U?', False, True, 0, 20, 0, 'st2', 0]]
SHEET = [['DOCTYPE', 'SCH', '1.1'], ['HEAD', {'originX': 0, 'originY': 0, 'version': '2.1', 'maxId': 9}], ['LINESTYLE', 'st1', '#ff0000', 1, '#00ff00', 2], ['FONTSTYLE', 'st2', '#0000ff', '#00ffff', 'Arial', 9, 1, 1, 1, 0, 1, 2],
         ['COMPONENT', 'c1', 'A.1', 200, 300, 90, 1, {}, 0], ['ATTR', 'a1', 'c1', 'Symbol', 'sa', False, False, None, None, 0, 'st2', 0], ['ATTR', 'a2', 'c1', 'Device', 'da', False, False, None, None, 0, 'st2', 0],
         ['ATTR', 'a3', 'c1', 'Designator', 'U1', False, True, 200, 320, 0, 'st2', 0], ['ATTR', 'a5', 'c1', 'Value', '5k', True, True, 210, 320, 90, 'st2', 0],
         ['WIRE', 'w1', [[100, 100, 200, 100], [200, 100, 200, 150]], 'st1', 0], ['ATTR', 'a4', 'w1', 'NET', 'CLK', False, True, 120, 100, 0, 'st2', 0], ['RECT', 'r1', 20, 110, 60, 90, 0, 0, 0, 'st1', 0], ['CIRCLE', 'o1', 30, 40, 20, 'st1', 0],
         ['POLY', 'p1', [0, 0, 10, 0, 10, 10], 1, 'st1', 0], ['ARC', 'k1', 0, 0, 5, 5, 10, 0, 'st1', 0], ['BEZIER', 'z1', [0, 0, 5, 5, 10, 5, 15, 0], 'st1', 0], ['TEXT', 't1', 300, 400, 90, 'note', 'st2', 0],
         ['OBJ', 'j1', 'n', 50, 60, 30, 20, 0, 0, 'data:image/svg+xml;base64,' + SVG, 0], ['OBJ', 'j2', 'n', 90, 60, 30, 20, 90, 1, 'data:image/png;base64,' + PNG, 0]]
INDEX = {'schematics': {'s1': {'name': 'Main', 'sheets': [{'name': 'P1', 'id': 1, 'uuid': 'u1'}]}}, 'pcbs': {}, 'boards': {}, 'config': {}, 'symbols': {'sa': {'title': 'SYM A', 'desc': 'd', 'type': 2}}, 'footprints': {'fa': {'title': 'FOOT', 'display_title': 'F', 'desc': 'd'}},
         'devices': {'da': {'title': 'DEV', 'description': 'told', 'custom_tags': {}, 'attributes': {'Symbol': 'sa', 'Footprint': 'fa', 'Designator': 'U?', 'Value': '5'}}}}

# The third version: a kind, an id and named values.
def pen(**k): return dict({'strokeColor': '#ff0000', 'strokeStyle': 1, 'fillColor': '#00ff00', 'strokeWidth': 2, 'fillStyle': 'SOLID'}, **k)
def font(**k): return dict({'color': '#0000ff', 'fillColor': '#00ffff', 'fontFamily': 'Arial', 'fontSize': 9, 'strikeout': False, 'underline': True, 'italic': True, 'fontWeight': True, 'align': 'LEFT_TOP', 'version': '2.0'}, **k)
def attr(i, parent, key, value, part='', x=0, y=0, turn=0, shown=True): return ('ATTR', i, font(partId=part, parentId=parent, key=key, value=value, keyVisible=False, valueVisible=shown, x=x, y=y, rotation=turn))
SYM3 = [('CANVAS', 'CANVAS', {'originX': 0, 'originY': 0}), ('PART', 'A.1', {'BBOX': [-20, -10, 20, 10], 'title': 'A'}), ('RECT', 'e1', pen(partId='A.1', dotX1=-20, dotY1=10, dotX2=20, dotY2=-10, radiusX=1, radiusY=1, rotation=0)),
        ('CIRCLE', 'e5', pen(partId='A.1', centerX=3, centerY=4, radius=2)), ('ELLIPSE', 'e13', pen(partId='A.1', centerX=3, centerY=4, radiusX=2, radiusY=-3, rotation=0)), ('ARC', 'e6', pen(partId='A.1', startX=-9, startY=-5, referX=-5, referY=-1, endX=-1, endY=-5)),
        ('BEZIER', 'e7', pen(partId='A.1', controls=[0, 0, 5, 5, 10, 5, 15, 0])), ('POLY', 'e8', pen(partId='A.1', points=[{'x': -2, 'y': 8}, {'x': -2, 'y': -8}, {'x': 4, 'y': 4}], closed=True)),
        ('TEXT', 'e9', font(partId='A.1', x=3, y=15, rotation=90, value='word')), ('OBJ', 'e10', {'partId': 'A.1', 'fileName': '', 'startX': 10, 'startY': 5, 'width': 30, 'height': 20, 'rotation': 0, 'isMirror': False, 'content': 'blob:pic'}),
        ('PIN', 'e2', {'partId': 'A.1', 'display': True, 'x': -40, 'y': 0, 'length': 20, 'rotation': 0, 'color': '#ff00ff', 'pinShape': 'CLOCK'}), attr('e3', 'e2', 'Pin Name', 'IN', 'A.1', -16, -5), attr('e4', 'e2', 'Pin Number', '1', 'A.1', -25),
        attr('e11', 'e2', 'Pin Type', 'IN', 'A.1', shown=False), attr('e12', '', 'Designator', 'U?', 'A.1', 0, 20), ('META', 'META', {'title': 'SYM A', 'description': 'd', 'tags': [], 'docType': 2, 'source': 'x'})]
SHEET3 = [('CANVAS', 'CANVAS', {'originX': 0, 'originY': 0}), ('COMPONENT', 'c1', {'partId': 'A.1', 'x': 200, 'y': 300, 'rotation': 90, 'isMirror': True, 'attrs': {}}), attr('a1', 'c1', 'Symbol', 'sa', shown=False), attr('a2', 'c1', 'Device', 'da', shown=False),
          attr('a3', 'c1', 'Designator', 'U1', x=200, y=320), attr('a5', 'c1', 'Value', '5k', x=210, y=320, turn=90), ('WIRE', 'w1', {'groupId': '', 'zIndex': 5}), ('LINE', 'l1', pen(lineGroup='w1', startX=100, startY=100, endX=200, endY=100)),
          ('LINE', 'l2', pen(lineGroup='w1', startX=200, startY=100, endX=200, endY=150)), attr('a4', 'w1', 'NET', 'CLK', x=120, y=100), ('RECT', 'r1', pen(dotX1=20, dotY1=110, dotX2=60, dotY2=90, radiusX=0, radiusY=0, rotation=0)), ('CIRCLE', 'o1', pen(centerX=30, centerY=40, radius=20)),
          ('ELLIPSE', 'o2', pen(centerX=30, centerY=40, radiusX=20, radiusY=10, rotation=0)), ('POLY', 'p1', pen(points=[{'x': 0, 'y': 0}, {'x': 10, 'y': 0}, {'x': 10, 'y': 10}], closed=True)), ('ARC', 'k1', pen(startX=0, startY=0, referX=5, referY=5, endX=10, endY=0)),
          ('BEZIER', 'z1', pen(controls=[0, 0, 5, 5, 10, 5, 15, 0])), ('TEXT', 't1', font(x=300, y=400, rotation=90, value='note')),
          ('OBJ', 'j1', {'fileName': '', 'startX': 50, 'startY': 60, 'width': 30, 'height': 20, 'rotation': 0, 'isMirror': False, 'content': 'blob:pic'}), ('OBJ', 'j2', {'fileName': '', 'startX': 90, 'startY': 60, 'width': 30, 'height': 20, 'rotation': 90, 'isMirror': True, 'content': 'data:image/png;base64,' + PNG}),
          ('TABLE', 'b1', {'startX': 400, 'startY': 200, 'rowSizes': [20, 20], 'colSizes': [50, 60], 'rowLocked': [0, 0], 'colLocked': [0, 0], 'rotation': 0, 'tableCell': [{'id': 'b2', 'value': 'in', 'rowIndex': 0, 'colIndex': 0, 'rowSpan': 1, 'colSpan': 1}]}), ('META', 'META', {'title': 'P1', 'schematic': 's1', 'zIndex': 1})]
MORE3 = {'SCH': ('s1', [('META', 'META', {'title': 'Main', 'board': '', 'zIndex': 1})]), 'DEVICE': ('da', [('META', 'META', {'title': 'DEV', 'description': 'told', 'tags': [], 'images': [], 'attributes': {'Symbol': 'sa', 'Footprint': 'fa', 'Designator': 'U?', 'Value': '5'}})]),
         'FOOTPRINT': ('fa', [('META', 'META', {'title': 'FOOT', 'description': 'd'})]), 'BLOB': ('BLOB', [('BLOB', 'pic', {'filename': '', 'content': 'data:image/svg+xml;base64,' + SVG})])}
DOCS3 = dict({'SYMBOL': ('sa', SYM3), 'SCH_PAGE': ('u1', SHEET3)}, **MORE3)

ODD = [None, '', 'ZZ', '7', True, False, 0, 1, -1, 2, 3, 2.5, 45, 270, -90, 12345, 50000, 3e9, -3e9, 1e20, 1e300, -0.0, '#12', '#12345', '#a1b2c3', '#a1b2c380', 'red', 'rgb(1,2,3)', 'rgba(1,2,3,0.5)', '$1N5', 'a/b {c}', '\u00e9~', [], {}, [1], [1, 2, 3], [[1, 2]], [[0, 0, 5, 0], [5, 0]], [0, 0, 5, 'L', 9], {'x': 1}]
files = []


def rows(items): return '\n'.join(json.dumps(x, ensure_ascii=False) for x in items)
def doc3(kind, uuid, items): return json.dumps({'type': 'DOCHEAD', 'ticket': 1}) + '||' + json.dumps({'docType': kind, 'uuid': uuid, 'client': 'x'}) + '|\n' + ''.join(json.dumps({'type': t, 'ticket': n, 'id': i}) + '||' + json.dumps(b, ensure_ascii=False) + '|\n' for n, (t, i, b) in enumerate(items, 2))


def put2(n, sym=SYM, sheet=SHEET):
    with zipfile.ZipFile(f'{R}{n}.epro', 'w') as z:
        for a, b in (('project.json', json.dumps(INDEX)), ('SHEET/s1/1.esch', rows(sheet)), ('SYMBOL/sa.esym', rows(sym))): z.writestr(zipfile.ZipInfo(a), b)
    files.append(f'{n}.epro')


def put3(n, **docs):
    with zipfile.ZipFile(f'{R}{n}.epro2', 'w') as z:
        for a, b in (('project2.json', json.dumps({'title': 'P', 'version': '3'})), ('p.epru', ''.join(doc3(k, *docs.get(k, v)) for k, v in DOCS3.items()))): z.writestr(zipfile.ZipInfo(a), b)
    files.append(f'{n}.epro2')


def spots(v, path=()):
    for k, x in (v.items() if isinstance(v, dict) else enumerate(v) if isinstance(v, (list, tuple)) else []):
        yield path + (k,), x
        yield from spots(x, path + (k,))


def changed(items):
    """Each record with one value changed or left out, or the record doubled, left out, or in front of all others."""
    for n, row in enumerate(items):
        head = f'{n}{row[0]}' + (f'-{row[3]}'.replace(' ', '') if row[0] == 'ATTR' and isinstance(row, list) else f'-{row[2]["key"]}'.replace(' ', '') if row[0] == 'ATTR' else '')
        yield f'{head}-twice', items[:n + 1] + items[n:]
        yield f'{head}-gone', items[:n] + items[n + 1:]
        yield f'{head}-first', [row] + items[:n] + items[n + 1:]
        for path, was in spots(row):
            if path == (0,): continue
            for number, w in enumerate(ODD + ['gone']):
                if type(w) == type(was) and w == was: continue
                new = json.loads(json.dumps(row)); o = new
                for k in path[:-1]: o = o[k]
                if w == 'gone' and isinstance(w, str):
                    if isinstance(row, tuple) and len(path) == 1: continue
                    del o[path[-1]]
                elif isinstance(row, tuple) and path == (2,) and not isinstance(w, (dict, list, type(None))): continue
                else: o[path[-1]] = w
                yield f'{head}-{".".join(map(str, path))}={number}{re.sub("[^-+.#0-9A-Za-z]", "_", json.dumps(w))}', items[:n] + [new] + items[n + 1:]


def clean(t, o): return re.sub(r'(?m)^\d{1,2}:\d\d:\d\d(?: [AP]M)?: |\(uuid "[^"]*"\)|[0-9a-f]{8}-[0-9a-f-]{27}|\(generator[^)]*\)', '', t.replace(o, 'OUT').replace(R, ''))


def go(exe, n):
    key = KEPT and exe == K and os.path.join(KEPT, hashlib.sha1(n.encode() + open(R + n, 'rb').read()).hexdigest() + '.json')
    if key and os.path.exists(key): return json.load(open(key))
    o = f'{R}{"kicad" if exe == K else "ours"}/{n}'; os.makedirs(o)
    try: r = subprocess.run(['prlimit', '--as=4000000000', exe, 'sch', 'import', R + n, '-o', o + '/out.kicad_sch'], capture_output=True, text=True, errors='replace', cwd=R, env=dict(os.environ, BLOOD_KICAD_BRIDGE='/nonexistent'), timeout=60)
    except subprocess.TimeoutExpired: return ['no end', '', '', {}]
    out = [r.returncode, clean(r.stdout, o), clean(r.stderr, o), {f: sorted(clean(open(f'{o}/{f}', errors='replace').read(), o).split('\n')) for f in sorted(os.listdir(o))}]
    for f in os.listdir(o): os.remove(f'{o}/{f}')
    if key:
        with open(f'{key}.{os.getpid()}', 'w') as f: json.dump(out, f)
        os.rename(f'{key}.{os.getpid()}', key)
    return out


def main():
    global files
    some, of = map(int, os.environ.get('PART', '1/1').split('/'))
    wanted = re.compile(os.environ.get('ONLY', ''))
    made = [('v2-plain', lambda: put2('v2-plain')), ('v3-plain', lambda: put3('v3-plain'))]
    for n, v in changed(SYM): made.append((f'v2-sym-{n}', lambda n=n, v=v: put2(f'v2-sym-{n}', sym=v)))
    for n, v in changed(SHEET): made.append((f'v2-sheet-{n}', lambda n=n, v=v: put2(f'v2-sheet-{n}', sheet=v)))
    for kind, (uuid, items) in DOCS3.items():
        for n, v in changed(items): made.append((f'v3-{kind}-{n}', lambda n=n, v=v, kind=kind, uuid=uuid: put3(f'v3-{kind}-{n}', **{kind: (uuid, v)})))
    made = [m for i, m in enumerate(made) if i % of == some - 1 and wanted.search(m[0])]
    for _, f in made: f()
    assert len(set(files)) == len(files)
    print(len(files), 'cases', flush=True)
    same = left = bad = ends = 0
    with ThreadPoolExecutor(int(os.environ.get('P', '3'))) as pool:
        for n, (k, o) in zip(files, pool.map(lambda n: (go(K, n), go(CLI, n)), files)):
            if k[0] == 'no end': ends += 1; print(f'{n}: KiCad does not end, ours {o[0]}')
            elif k == o or (k[0] in (-11, -6, -8) or k[0] == 255 and 'Unhandled exception' in k[1] + k[2]) and o[0] == 3: same += 1
            elif o[0] == 254 or '/nonexistent' in str(o[2]) + str(o[1]): left += 1; print(f'{n}: left to KiCad, {k[0]} {(k[1] + k[2])[-200:]!r}')
            else:
                bad += 1
                what = 'status' if k[0] != o[0] else 'messages' if k[1:3] != o[1:3] else 'files'
                print(f'{n}: DIFFERS in {what}')
                if what == 'files':
                    for f in sorted(set(k[3]) | set(o[3])):
                        a, b = k[3].get(f, []), o[3].get(f, [])
                        if a != b: print(f'  {f}: KiCad {[x.strip() for x in a if x not in b][:12]!r}\n  {" " * len(f)}  ours  {[x.strip() for x in b if x not in a][:12]!r}'[:1500])
                else: print(f'  KiCad {k[0]} {(k[1] + k[2])[-260:]!r}\n  ours  {o[0]} {(o[1] + o[2])[-260:]!r}')
    print(f'{same} of {len(files) - ends} the same, {left} left to KiCad, {bad} differ' + (f'; KiCad does not end on {ends}' if ends else ''))
    return left + bad > 0


sys.exit(main())
