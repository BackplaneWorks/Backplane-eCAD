#!/usr/bin/env python3
"""`fp upgrade` and `sym upgrade` of libraries of EasyEDA's professional edition, second version, that are damaged or odd, with ours and
with KiCad: bytes that are no text, lost files, records and indexes with something wrong, archives cut off or with something in front.

easyedapro_library2.py CLI KICAD_CLI      P how many run at once (2), ONLY picks by name

KiCad crashes where a footprint has no file. Ours ends with exit 2 there, with the same footprints made.
"""
import json, os, re, subprocess, sys, tempfile, zipfile
from concurrent.futures import ThreadPoolExecutor

CLI, K = map(os.path.abspath, sys.argv[1:3])
HOLD = tempfile.TemporaryDirectory(prefix='easyedapro-library2-', dir=os.environ.get('BP_TMP')); R = HOLD.name + '/'
def pad(n, x, y, shape): return ['PAD', 'p' + n, 0, '', 1, n, x, y, 0, None, shape, [], 0, 0, 0, 1, 0, 2, 2, 0, 0, 0]
def foot(*rows): return '\n'.join(json.dumps(r) for r in [['DOCTYPE', 'FOOTPRINT', '1.4'], ['CANVAS', 10, 20, 'mm'], *rows]).encode()
FOOTS = {'fa': foot(pad('1', 0, 50, ['RECT', 40, 60, 0]), pad('2', 100, 0, ['RECT', 40, 60, 50]), ['POLY', 'e1', 0, '', 3, 6, [-50, 100, 'L', 850, 100, 850, -100], 0], ['STRING', 'e6', 0, 3, 1, 1, 'x', 'default', 45, 6, 0, 0, 3, 0, 0, 0, 0, 0]),
         'fb': foot(pad('1', -40, 0, ['RECT', 40, 40, 0]), pad('2', 40, 0, ['ELLIPSE', 40, 40])), 'fc': foot(pad('1', 0, 0, ['OVAL', 40, 60])), 'unused': foot(pad('1', 0, 0, ['OVAL', 40, 60]))}
idx = {'footprints': {k: {'title': t} for k, t in {'fa': 'PART A', 'fb': 'b:c/d', 'fc': 'PART A', 'unused': 'NOT USED'}.items()},
       'devices': {'da': {'title': 'da', 'attributes': {'Footprint': 'fa', '3D Model': 'm1', '3D Model Title': 'Body/One ', '3D Model Transform': '39.3701,19.685,0,90,0,0,5,-10,2'}}, 'db': {'title': 'db', 'attributes': {'Footprint': 'fb'}}}}
ESYM = b'["DOCTYPE","SYMBOL","1.1"]\n["HEAD",{"originX":0,"originY":0,"version":"2.1","maxId":9}]\n["PART","A.1",{"BBOX":[-20,-10,20,10]}]\n["RECT","e1",-20,10,20,-10,0,0,0,"st1",0]\n["PIN","e2",1,null,-40,0,20,0,null,0,0,1]\n["ATTR","e3","e2","NAME","IN",false,true,-16,-5,0,"st2",0]\n["ATTR","e4","e2","NUMBER","1",false,true,-25,0,0,"st2",0]'
idx['symbols'] = {'sa': {'title': 'SYM A'}, 'sb': {'title': 'SYM B'}}
base = [(f'FOOTPRINT/{k}.efoo', t) for k, t in FOOTS.items()] + [('SYMBOL/sa.esym', ESYM), ('SYMBOL/sb.esym', ESYM)]
cases = {}
def case(n, i=idx, ms=base, end='elibz', raw=None):
    p = R + n + '.' + end; cases[n] = p
    if raw is not None: open(p, 'wb').write(raw); return
    with zipfile.ZipFile(p, 'w') as w:
        if i is not None: w.writestr('project.json', i if isinstance(i, (str, bytes)) else json.dumps(i))
        for a, b in ms: w.writestr(a, b)
def swap(f, which='.efoo', only='fa'): return [(n, f(t) if n.endswith(which) and only in n else t) for n, t in base]
def index(**m): d = json.loads(json.dumps(idx)); d.update(m); return d
case('plain'); case('lostfile', ms=[m for m in base if 'fb.efoo' not in m[0] and 'sb.esym' not in m[0]]); case('allfiles_lost', ms=[])
for k, b in {'ff': b'\xff', 'sur': b'\xed\xa0\x80', 'nul': b'\0', 'late': b'\xff' * 3, 'big': b'\xf4\x90\x80\x80', 'over': b'\xe0\x81\x81'}.items():
    for which, only in (('.efoo', 'fa'), ('.esym', 'sa')):
        t = which[1:]
        case(f'{t}_{k}_start', ms=swap(lambda x: b + x, which, only)); case(f'{t}_{k}_end', ms=swap(lambda x: x + b'\n' + b, which, only)); case(f'{t}_{k}_line', ms=swap(lambda x: x.replace(b'\n', b'\n' + b + b'\n', 1), which, only)); case(f'{t}_{k}_word', ms=swap(lambda x: x.replace(b'"', b'"' + b, 1), which, only))
    case(f'index_{k}', i=json.dumps(idx).encode().replace(b'PART A', b'PART' + b))
for w, f in {'badrow': lambda x: x + b'\n["PAD"]', 'badtype': lambda x: x + b'\n["PAD","q",0,"",1,"1","x",0,0,null,["RECT",1,1,0],[],0,0,0,1,0,2,2,0,0,0]', 'notjson': lambda x: x + b'\nhello', 'blank': lambda x: x.replace(b'\n', b'\n\n', 1), 'empty': lambda x: b'', 'number': lambda x: x + b'\n7', 'bom': lambda x: b'\xef\xbb\xbf' + x, 'cr': lambda x: x.replace(b'\n', b'\r') + b'\r'}.items():
    for which, only in (('.efoo', 'fa'), ('.efoo', 'fc'), ('.esym', 'sa'), ('.esym', 'sb')): case(f'{which[1:]}_{only}_{w}', ms=swap(f, which, only))
for n, v in {'list': [], 'null': None, 'text': 'x', 'none': {}, 'num': 4, 'listed': [{'title': 'q'}]}.items():
    for k in ('footprints', 'symbols', 'devices'): case(f'{k}_{n}', i=index(**{k: v}))
for k in ('footprints', 'symbols', 'devices'): case(f'{k}_gone', i={a: b for a, b in idx.items() if a != k})
for n, v in {'notitle': {}, 'null': None, 'num': 5, 'numtitle': {'title': 5}, 'empty': {'title': ''}, 'show': {'title': 'a', 'display_title': 'B'}, 'shownull': {'title': 'a', 'display_title': None}}.items():
    case(f'item_{n}', i=index(footprints=dict(idx['footprints'], fa=v), symbols=dict(idx['symbols'], sa=v)))
case('noindex', i=None); case('badindex', i='{"a":'); case('nullindex', i='null'); case('hollow', i=None, ms=[]); case('notzip', raw=b'hello'); case('void', raw=b'')
full = open(cases['plain'], 'rb').read(); case('head', raw=b'xxxx' + full); case('tail', raw=full + b'xx'); case('cut', raw=full[:len(full) // 2])

case('hollow2', i=None, ms=[], end='elibz2'); case('cut2', raw=full[:len(full) // 2], end='elibz2'); case('short', raw=b'junk PK junk'); case('uppernot', raw=b'hello', end='ELIBZ'); case('upperzip', end='Zip'); case('hollowzip', i=None, ms=[], end='zip'); case('cutzip', raw=full[:len(full) // 2], end='zip')
case('lostlast', ms=[m for m in base if 'unused.efoo' not in m[0]])
for only in ('fb', 'unused'): case(f'foot_{only}_badrow', ms=swap(lambda x: x + b'\n["PAD"]', '.efoo', only))
def dev(**m): d = json.loads(json.dumps(idx)); d['devices'] = dict(d['devices'], zz=m); return d
case('tags_text', i=dev(title='q', custom_tags='key:word', attributes={'Symbol': 'sa'})); case('tags_object', i=dev(title='q', custom_tags={'a': 'b'}, attributes={'Symbol': 'sa', 'Footprint': 'fa'}))
case('dev_desc', i=dev(title='q', desc='one', description='two', attributes={'Symbol': 'sa', 'Footprint': 5})); case('dev_baddesc', i=dev(title='q', desc=4)); case('dev_badtitle', i=dev(title=None)); case('dev_attrs', i=dev(title='q', attributes=[1])); case('dev_num', i=dict(dev(title='q', attributes={'Symbol': 7, 'X': True}), symbols={'7': {'title': 'S'}}), ms=base + [('SYMBOL/7.esym', ESYM)])

for n, t in {'few': '1,2,3', 'nan': 'nan,0,0,0,0,0,0,0,0', 'words': 'a,b,c,d,e,f,g,h,i', 'none': '', 'inf': 'inf,1,1,1,1,1,1,1,1', 'more': '1,2,3,4,5,6,7,8,9,10', 'big': '1e300,1,1,1,1,1,1,1,1'}.items(): case('body_' + n, i=dev(title='q', attributes={'Footprint': 'fb', '3D Model': 'm', '3D Model Transform': t}))
case('asepro', end='epro'); case('aszip', end='zip'); case('upper', end='ELIBZ'); cases['efoo'] = R + 'one.efoo'; open(R + 'one.efoo', 'wb').write(next(t for n, t in base if 'fa.efoo' in n))
def clean(t): return re.sub(r'\d\d:\d\d:\d\d(?: [AP]M)?: |\(uuid "[^"]*"\)', '', t)
def go(exe, kind, n):
    o = f'{R}{kind}_{"k" if exe == K else "o"}_{n}' + ('.kicad_sym' if kind == 'sym' else '.pretty')
    env = dict(os.environ, **({} if exe == K else {'BLOOD_KICAD_BRIDGE': '/nonexistent'}))
    try: r = subprocess.run([exe, kind, 'upgrade', cases[n], '-o', o], capture_output=True, text=True, errors='replace', timeout=50, cwd=R, env=env)
    except subprocess.TimeoutExpired: return ('time', '', '', {})
    fs = {}
    if os.path.isdir(o): fs = {f: clean(open(o + '/' + f, errors='replace').read()) for f in sorted(os.listdir(o))}
    elif os.path.exists(o): fs = {'lib': clean(open(o, errors='replace').read())}
    return (r.returncode, clean(r.stdout).replace(o, 'OUT'), clean(r.stderr).replace(o, 'OUT'), {re.sub(r'generator[^)]*', '', k): re.sub(r'\(generator[^)]*\)', '', v) for k, v in fs.items()})
def one(a):
    kind, n = a; return a, go(K, kind, n), go(CLI, kind, n)
same = left = bad = 0
with ThreadPoolExecutor(int(os.environ.get('P', '2'))) as p:
    for (kind, n), k, o in p.map(one, [(kind, n) for kind in ('fp', 'sym') for n in cases if re.search(os.environ.get('ONLY', ''), n)]):
        if k == o or k[0] in (-11, -6) and o[0] == 2 and k[3] == o[3]: same += 1; continue
        if 'bridge' in (o[2] + o[1]).lower() or o[0] == 254 or '/nonexistent' in o[2]: left += 1; print(f'{kind} {n}: LEFT; KiCad {k[0]} {(k[1] + k[2])[-230:]!r} {list(k[3])}'); continue
        bad += 1; print(f'{kind} {n}: DIFFERS\n   K {k[0]} {(k[1] + k[2])[-260:]!r} {list(k[3])}\n   O {o[0]} {(o[1] + o[2])[-260:]!r} {list(o[3])}')
        for f in k[3]:
            if f in o[3] and k[3][f] != o[3][f]: print('   text of', f)
print(f'{same} of {same + left + bad} the same, {left} left to KiCad')
sys.exit(bad + left > 0)
