#!/usr/bin/env python3
"""`sch import` of small EasyEDA Pro projects whose project.json has one thing changed, with ours and with KiCad.

sch_easyedapro_index.py CLI KICAD_CLI      P how many run at once (3), ONLY picks by name, PART=2/4 the second of four parts

Every value in turn is replaced by one of each kind or left out. Compared are exit status, messages and the files made, without
their ids and the order of their lines, as KiCad sorts sheets by random ids. Where KiCad crashes ours has to end with exit 3.
"""
import copy, json, os, re, subprocess, sys, tempfile, zipfile
from concurrent.futures import ThreadPoolExecutor

CLI, K = map(os.path.abspath, sys.argv[1:3])
HOLD = tempfile.TemporaryDirectory(prefix='sch-easyedapro-index-', dir=os.environ.get('BP_TMP')); R = HOLD.name + '/'
def rows(*r): return '\n'.join(json.dumps(x) for x in r)
SYM = rows(['DOCTYPE', 'SYMBOL', '1.1'], ['HEAD', {'originX': 0, 'originY': 0, 'version': '2.1', 'maxId': 9}], ['PART', 'A.1', {'BBOX': [-20, -10, 20, 10]}], ['RECT', 'e1', -20, 10, 20, -10, 0, 0, 0, 'st1', 0],
           ['PIN', 'e2', 1, None, -40, 0, 20, 0, None, 0, 0, 1], ['ATTR', 'e3', 'e2', 'NAME', 'IN', False, True, -16, -5, 0, 'st2', 0], ['ATTR', 'e4', 'e2', 'NUMBER', '1', False, True, -25, 0, 0, 'st2', 0])
SHEET = rows(['DOCTYPE', 'SCH', '1.1'], ['HEAD', {'originX': 0, 'originY': 0, 'version': '2.1', 'maxId': 9}], ['COMPONENT', 'c1', 'A.1', 200, 300, 0, 0, {}, 0], ['ATTR', 'a1', 'c1', 'Symbol', 'sa', False, False, None, None, 0, 'st1', 0],
             ['ATTR', 'a2', 'c1', 'Device', 'da', False, False, None, None, 0, 'st1', 0], ['ATTR', 'a3', 'c1', 'Designator', 'U1', False, True, 200, 320, 0, 'st1', 0], ['WIRE', 'w1', [[100, 100, 200, 100]], 'st1', 0])
INDEX = {'schematics': {'s1': {'name': 'Main', 'sheets': [{'name': 'P1', 'id': 1, 'uuid': 'u1'}]}}, 'pcbs': {}, 'boards': {}, 'config': {}, 'symbols': {'sa': {'title': 'SYM A', 'desc': 'd', 'type': 2}}, 'footprints': {'fa': {'title': 'FOOT', 'display_title': 'F', 'desc': 'd'}},
         'devices': {'da': {'title': 'DEV', 'description': 'told', 'custom_tags': {'a': 'b'}, 'attributes': {'Symbol': 'sa', 'Footprint': 'fa', 'Designator': 'U?', 'Value': '5'}}}}
OTHER = ['ZZ', '', 0, 1, 2.5, None, True, [], {}, [{}], [1]]
def spots(v, path=()):
    for k, x in (v.items() if isinstance(v, dict) else enumerate(v) if isinstance(v, list) else []): yield path + (k,), x; yield from spots(x, path + (k,))
def put(n, index, members=(('SHEET/s1/1.esch', SHEET), ('SYMBOL/sa.esym', SYM))):
    p = f'{R}{n}.epro'
    with zipfile.ZipFile(p, 'w') as z:
        if index is not None: z.writestr('project.json', index if isinstance(index, (str, bytes)) else json.dumps(index))
        for a, b in members: z.writestr(a, b)
    files.append(n)
files = []
put('plain', INDEX); put('noindex', None); put('null', 'null'); put('list', '[]'); put('notjson', '{"a"'); put('bytes', json.dumps(INDEX).encode().replace(b'Main', b'Ma\xff')); put('half', json.dumps(INDEX).encode().replace(b'Main', b'Ma\xed\xa0\x80')); put('nofiles', INDEX, ())
two = copy.deepcopy(INDEX); two['schematics']['s1']['sheets'].append({'name': 'P2', 'id': 2}); put('two', two, (('SHEET/s1/1.esch', SHEET), ('SHEET/s1/2.esch', SHEET), ('SYMBOL/sa.esym', SYM)))
two = copy.deepcopy(INDEX); two['schematics']['s0'] = {'name': 'Other', 'sheets': []}; put('choice', two)
open(R + 'cut.epro', 'wb').write(open(R + 'plain.epro', 'rb').read()[:300]); open(R + 'front.epro', 'wb').write(b'in front' + open(R + 'plain.epro', 'rb').read()); open(R + 'notzip.epro', 'wb').write(b'hello'); files += ['cut', 'front', 'notzip']
zipfile.ZipFile(R + 'hollow.epro', 'w').close(); files.append('hollow')
with zipfile.ZipFile(R + 'device.epro', 'w') as z:
    for a, b in [('device.json', json.dumps(INDEX)), ('SHEET/s1/1.esch', SHEET), ('SYMBOL/sa.esym', SYM)]: z.writestr(a, b)
files.append('device')
for n in ('plain', 'cut', 'front', 'notzip', 'hollow', 'device'): open(f'{R}as{n}.zip', 'wb').write(open(f'{R}{n}.epro', 'rb').read()); files.append(f'as{n}.zip')
for i, (path, x) in enumerate(spots(INDEX)):
    for w in OTHER + ['gone']:
        if type(w) == type(x) and w == x: continue
        v = copy.deepcopy(INDEX); o = v
        for k in path[:-1]: o = o[k]
        if isinstance(w, str) and w == 'gone': del o[path[-1]]
        else: o[path[-1]] = w
        put(f'{".".join(map(str, path))}={json.dumps(w)}'.replace('/', '_').replace('"', ''), v)
def clean(t, o): return re.sub(r'(?m)^\d{1,2}:\d\d:\d\d(?: [AP]M)?: |\(uuid "[^"]*"\)|[0-9a-f]{8}-[0-9a-f-]{27}|\(generator[^)]*\)', '', t.replace(o, 'OUT'))
def go(exe, n):
    o = f'{R}{"kicad" if exe == K else "ours"}/{n}'; os.makedirs(o)
    r = subprocess.run([exe, 'sch', 'import', R + (n if n.endswith('.zip') else n + '.epro'), '-o', o + '/out.kicad_sch'], capture_output=True, text=True, errors='replace', cwd=R, env=dict(os.environ, BLOOD_KICAD_BRIDGE='/nonexistent'), timeout=100)
    return r.returncode, clean(r.stdout, o), clean(r.stderr, o), {f: sorted(clean(open(f'{o}/{f}', errors='replace').read(), o).split('\n')) for f in sorted(os.listdir(o))}
some, of = map(int, os.environ.get('PART', '1/1').split('/'))
files = [n for i, n in enumerate(files) if i % of == some - 1 and re.search(os.environ.get('ONLY', ''), n)]
same = left = bad = 0
with ThreadPoolExecutor(int(os.environ.get('P', '3'))) as pool:
    for n, (k, o) in zip(files, pool.map(lambda n: (go(K, n), go(CLI, n)), files)):
        if k == o or k[0] in (-11, -6) and o[0] == 3: same += 1
        elif o[0] == 254 or '/nonexistent' in o[2] + o[1]: left += 1; print(f'{n}: left to KiCad, {k[0]} {(k[1] + k[2])[-200:]!r}')
        else: bad += 1; print(f'{n}: DIFFERS in {"status" if k[0] != o[0] else "messages" if k[1:3] != o[1:3] else "files " + str([f for f in k[3] if k[3][f] != o[3].get(f)])}\n  KiCad {k[0]} {(k[1] + k[2])[-260:]!r}\n  ours  {o[0]} {(o[1] + o[2])[-260:]!r}')
print(f'{same} of {len(files)} the same, {left} left to KiCad')
sys.exit(left + bad > 0)
