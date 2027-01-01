#!/usr/bin/env python3
"""Imports boards of EasyEDA's standard edition with ours and with KiCad, and compares what they write and say.

easyeda_import.py CLI KICAD_CLI [BOARD.json|BOARD.zip ...]

Without boards it makes small ones for the things few real boards have: arcs, regions, pours, texts, dimensions, pads of all
shapes, turned parts on both sides, bodies, archives and broken files. Compared are the board, its library, the report and the messages.
"""
import io, json, os, re, subprocess, sys, tempfile, zipfile
from concurrent.futures import ThreadPoolExecutor
from pcb_import_status import deferred

HERE = os.path.dirname(os.path.abspath(__file__))
CLI, KICAD, GIVEN = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2]), [os.path.abspath(p) for p in sys.argv[3:]]
ROOT = tempfile.mkdtemp(prefix='easyeda-import-', dir=os.environ.get('BP_TMP'))
D = ROOT + '/in/'
os.makedirs(D)
MAPS = {}

NAMES = {1: 'TopLayer', 2: 'BottomLayer', 3: 'TopSilkLayer', 4: 'BottomSilkLayer', 5: 'TopPasteMaskLayer', 6: 'BottomPasteMaskLayer', 7: 'TopSolderMaskLayer', 8: 'BottomSolderMaskLayer',
         9: 'Ratlines', 10: 'BoardOutLine', 11: 'Multi-Layer', 12: 'Document', 13: 'TopAssembly', 14: 'BottomAssembly', 15: 'Mechanical', 19: '3DModel', 21: 'Inner1', 22: 'Inner2', 23: 'Inner3', 24: 'Inner4',
         'Hole': 'Hole', 'DRCError': 'DRCError', 99: 'ComponentShapeLayer', 100: 'LeadShapeLayer', 101: 'ComponentPolarityLayer'}
def doc(shapes, inner=0, head=None, layers=None, **more):
    rows = [f'{k}~{v}~#FF0000~true~false~{"false" if isinstance(k, int) and 21 <= k <= 40 and k > 20 + inner else "true"}~' for k, v in NAMES.items()] if layers is None else layers
    return dict({'head': dict({'docType': '3', 'editorVersion': '6.5.34', 'x': '4000', 'y': '3000'}, **(head or {})), 'canvas': 'CA~1000~1000', 'shape': shapes, 'layers': rows}, **more)
def f(name, shapes, **more): open(D + name + '.json', 'w').write(json.dumps(doc(shapes, **more)))
BOX = ['TRACK~1~10~~4000 3000 4200 3000 4200 3150 4000 3150 4000 3000~o1~0']
def lib(x, y, rot, rows, layer=1, pack='PART', ref='U1', more=''):
    texts = [f'TEXT~P~{x}~{y - 5}~0.6~{rot}~0~{3 if layer == 1 else 4}~~4.5~{ref}~M 0 0~~t1~', f'TEXT~N~{x}~{y + 9}~0.6~{rot}~0~{3 if layer == 1 else 4}~~4.5~10k~M 0 0~none~t2~']
    return '#@$'.join([f'LIB~{x}~{y}~package`{pack}`Contributor`me`{more}~{rot}~~g{ref}~{layer}~uuid~0~~yes~~'] + texts + rows)
def pad(shape, x, y, w, h, layer=1, net='', num='1', hole='0', pts='', rot=0, length='', plated='Y', paste='0', mask='0.2'):
    return f'PAD~{shape}~{x}~{y}~{w}~{h}~{layer}~{net}~{num}~{hole}~{pts}~{rot}~p{num}~{length}~~{plated}~0~{paste}~{mask}~{x},{y}'
def body(x, y, **a): return 'SVGNODE~' + json.dumps({'gId': 'g3', 'nodeName': 'g', 'nodeType': 1, 'layerid': '19', 'attrs': dict({'c_etype': 'outline3D', 'title': 'R/06:03', 'uuid': 'abc', 'c_width': '6.3', 'c_height': '3.15001', 'c_origin': f'{x},{y}', 'c_rotation': '0,0,90', 'z': '-1.5'}, **a)}, separators=(',', ':'))

f('tracks', BOX + ['TRACK~1~1~GND~4010 3010 4050 3010 4060 3020~a~0', 'TRACK~0.6~2~VCC~4010 3020 4050 3021.5~a~0', 'TRACK~1~21~~4010 3030 4050 3030~a~0', 'TRACK~1~3~~4010 3040 4050 3040 4055 3045~a~0', 'TRACK~0~12~~4010 3050 4050 3050~a~0', 'TRACK~1~Hole~~1 1 2 2~a', 'TRACK~1~99~~4010 3060 4050 3060~a',
    'VIA~4020~3070~2.4~GND~0.6~v1~0', 'VIA~4030~3070~3.33~~0.777~v2', 'HOLE~4040~3070~1.4764~h1~0', 'HOLE~4050~3070~3~h2~0', pad('ELLIPSE', 4060, 3070, 6, 6, 11, 'GND', '1', '1.5'), pad('RECT', 4075, 3070, 6, 4, 11, 'GND', '2', '1', rot=30, length='4'), pad('OVAL', 4090, 3070, 4, 8, 1, 'VCC', '3', rot=45), pad('ELLIPSE', 4100, 3070, 4, 4, 11, 'VCC', '4', '2', plated='N')], inner=2)
f('arcs', BOX + [f'ARC~1~{l}~{n}~M {x} 3020 A {r} {r} 0 {far} {cw} {x + 10} 3030~~a~0' for l, n, x, r, far, cw in [(3, '', 4010, 10, 0, 1), (3, '', 4030, 10, 0, 0), (3, '', 4050, 12, 1, 1), (3, '', 4070, 12, 1, 0), (1, 'GND', 4090, 10, 0, 1), (2, '', 4110, 7.1, 0, 0), (12, '', 4130, 100, 0, 1)]]
    + ['ARC~1~10~~M4100,3100 A5,5 0 0,1 4110 3100~~b~0', 'CIRCLE~4020~3080~5~1~3~c1~0~~', 'CIRCLE~4040~3080~5~0~1~c2~0~~GND', 'CIRCLE~4060~3080~0.118~0.2362~101~c3~0~~', 'CIRCLE~4080~3080~4~0.5~10~c4~0~~',
       'RECT~4020~3100~10~5~3~r1~0~1~none~~~', 'RECT~4040~3100~10~5~1~r2~0~1~#FF0000~~GND~', 'RECT~4060~3100~10~5~12~r3~0~~none~~~'])
REGION = 'M 4010 3010 L 4030 3010 L 4030 3030 L 4010 3030 Z M 4015 3015 L 4025 3015 L 4025 3025 L 4015 3025 Z'
ROUND = 'M 4050 3010 L 4070 3010 A 5 5 0 0 1 4070 3020 L 4050 3020 A 5 5 0 0 1 4050 3010 Z'
CURVE = 'M4090,3010 C4095,3000 4105,3000 4110,3010 L4110,3020 4090,3020 Z'
f('regions', BOX + [f'SOLIDREGION~{l}~{n}~{p}~{k}~r~~~~0' for l, n, p, k in [(1, 'GND', REGION, 'solid'), (2, '', ROUND, 'solid'), (3, '', CURVE, 'solid'), (1, 'GND', ROUND.replace('3010', '3040').replace('3020', '3050'), 'cutout'), (12, '', 'M 4010 3060 L 4020 3060 L 4020 3070', 'solid'), (7, '', 'M 4030 3060 L 4040 3060 Z', 'solid'), (100, '', 'M 4050 3060 L 4060 3060 L 4060 3070 Z', 'npth')]]
    + ['SOLIDREGION~11~~M 4100 3060 L 4120 3060 A 0.9843 0.9843 0 0 1 4120 3061.9686 L 4100 3061.9686 A 0.9843 0.9843 0 0 1 4100 3060 Z ~npth~s~~~~0'])
def pour(x, w='1', layer=1, net='GND', clear='1', fill='solid', how='spoke', keep='none', fills='[]', order='1', style='', spoke='1'):
    return f'COPPERAREA~{w}~{layer}~{net}~M {x} 3010 L {x + 20} 3010 L {x + 20} 3030 L {x} 3030 Z ~{clear}~{fill}~c~{how}~{keep}~{fills}~0~g~{order}~1~2~1~{style or "yes"}~{spoke}'
f('pours', BOX + [pour(4010, fills='[["M 4011 3011 L 4029 3011 L 4029 3029 L 4011 3029 Z M 4015 3015 L 4020 3015 L 4020 3020 L 4015 3020 Z"]]'), pour(4040, how='direct', keep='yes', order='2', w='0.2'), pour(4070, layer=2, net='', order='99', style='none'), pour(4100, layer=21, clear='0.3', spoke='3'),
    pour(4130, fills='[["M 4131 3011 L 4149 3011 A 5 5 0 0 1 4149 3021 L 4131 3021 Z"],["M 4131 3024 L 4149 3024 L 4149 3029 Z"]]'), pour(4160, fills='not json'), 'COPPERAREA~1~1~GND~M 4010 3050 L 4030 3050 L 4030 3070 Z~1~solid~c~spoke~none~[]'], inner=2)
f('texts', BOX + [f'TEXT~L~{4010 + 30 * (i % 6)}~{3020 + 20 * (i // 6)}~{w}~{r}~{m}~{l}~~{h}~{t}~M 0 0~{d}~t~{face}' for i, (w, r, m, l, h, t, d, face) in enumerate([
    (.6, 0, 0, 3, 4.5, 'Plain', '', ''), (.8, 90, 0, 3, 8, 'Turned', '', ''), (.8, 45, 0, 1, 5, 'Copper', '', ''), (.6, 30, 1, 4, 5, 'Back', '', ''), (.6, 0, 1, 2, 5, 'Back Cu', '', ''), (.6, 0, 0, 3, 5, 'Hidden', 'none', ''),
    (.6, 0, 0, 3, 5, 'a&amp;b &lt;x&gt; &#937;', '', ''), (.6, 0, 0, 3, 5, 'two\\nlines', '', ''), (0, 0, 0, 12, 5, 'No pen', '', ''), (.6, 0, 0, 3, 0.05, 'tiny', '', ''), (.6, 270, 0, 13, 5, 'Fab', '', ''), (.6, 400, 0, 3, 5, 'Far turned', '', ''),
    (.6, 0, 0, 3, 5, '数字 mixed 晶体管', '', 'No Such Font'), (.6, 0, 0, 3, 5, 'A（全角）、B', '', 'No Such Font'), (.6, 0, 0, 3, 5, '${VAR} {x} ~{a}', '', '')])])
f('dims', BOX + ['DIMENSION~3~M 4010 3010 L 4050 3010 M 4010 3005 L 4010 3015 M 4050 3005 L 4050 3015~d~6~0~~1', 'DIMENSION~12~M 4010 3030 L 4050 3035 L 4060 3040~d', 'DIMENSION~10~~d'])
f('pictures', BOX + ['SVGNODE~' + json.dumps({'gId': 'g', 'nodeName': 'path', 'nodeType': 1, 'layerid': l, 'attrs': a}) for l, a in [('3', {'d': REGION}), ('4', {'d': REGION + ' ' + CURVE}), ('1', {'d': ROUND}), ('3', {'id': 'x'}), ('19', {'d': REGION})]])
PADS = [pad('RECT', 4050, 3050, 4, 6, 1, 'A'), pad('RECT', 4060, 3050, 4, 6, 1, 'B', '2', rot=90), pad('ELLIPSE', 4050, 3065, 5, 5, 11, 'A', 'K1', '1.2'), pad('OVAL', 4060, 3065, 8, 4, 11, 'B', '4', '1', length='3', rot=15), pad('OVAL', 4070, 3065, 4, 4, 1, 'B', '5', hole='', paste='', mask=''), pad('POLYGON', 4072, 3050, 6, 6, 1, 'C', '6', pts='4070 3047 4075 3047 4075 3053 4072 3054 4070 3053'), pad('RECT', 4080, 3050, 4, 0, 1, 'C', '7'), pad('RECT', 4080, 3060, 3, 5, 2, 'C', '8', rot=10), pad('ROUND', 4080, 3070, 3, 5, 1, '', '9', paste='-0.3')]
ROWS = PADS + ['HOLE~4045~3060~1.5~h~0', 'VIA~4065~3057~2.4~A~0.6~v~0', 'TRACK~0.6~3~~4045 3045 4085 3045 4085 3072~s~0', 'TRACK~0.6~99~~4045 3045 4085 3045~s~0', 'ARC~0.6~3~~M 4050 3040 A 5 5 0 0 1 4060 3040~~a~0', 'CIRCLE~4046~3046~1~0.4~101~c~0~~', 'RECT~4050~3074~8~4~3~r~0~0.5~none~~~', 'SOLIDREGION~99~~M 4048 3048 L 4082 3048 L 4082 3068 A 3 3 0 0 1 4076 3068 L 4048 3068 Z~solid~z~~~~0', 'SOLIDREGION~1~A~M 4090 3048 L 4096 3048 L 4096 3055 Z~solid~z~~~~0', 'SOLIDREGION~5~~M 4090 3058 L 4096 3058 L 4096 3065 Z~solid~z~~~~0', body(4060, 3055)]
for back in (1, 2):
    for i, r in enumerate(['', 0, 90, 30, 211.7, 355]):
        f(f'part{back}_{i}', BOX + [lib(4060, 3055, r, ROWS, back)])
f('same', BOX + [lib(4060 + 25 * i, 3055 + 7 * i, r, [pad('ELLIPSE', 4055 + 25 * i, 3055 + 7 * i, 5, 5, 11, 'A', '1', '1.2'), pad('ELLIPSE', 4065 + 25 * i, 3055 + 7 * i, 5, 5, 11, 'B', '2', '1.2')], ref=f'R{i}') for i, r in enumerate([0, 0, 90, 90, 180])]
    + [lib(4060, 3100, 0, [pad('RECT', 4058, 3100, 2, 2, hole=h), pad('RECT', 4062, 3100, 2, 2, hole=h, num='2')], pack='SMD' + h, ref=r) for h, r in [('', 'C1'), ('', 'C2'), ('0', 'C3'), ('0', 'C4'), ('0.5', 'C5'), ('0.5', 'C6')]]
    + [lib(4060, 3120, 0, [pad('ELLIPSE', 4058, 3120, 3, 3, 11, 'N', '1', '1', plated='N')], pack='NPTH', ref=r) for r in ('H1', 'H2')])
f('edges', [lib(4060, 3055, 40, ['TRACK~1~10~~4000 3000 4200 3000 4200.5 3150~o~0', 'TRACK~1~10~~4200 3152 4000 3150 4001 3001~o~0', pad('RECT', 4058, 3100, 2, 2)], pack='a:b/c<d>', ref='J 1')])
f('bodies', BOX + [lib(4020 + 30 * i, 3055, r, [pad('RECT', 4020 + 30 * i, 3055, 2, 2), body(4021 + 30 * i, 3056, **a)], back, ref=f'M{i}') for i, (r, back, a) in enumerate([(0, 1, {}), (90, 1, {'c_rotation': '10,20,30'}), (90, 2, {}), (33, 2, {'c_rotation': '10,20,30', 'z': '3'}), (0, 1, {'c_rotation': '1,2', 'c_origin': '5', 'title': 'x'})])] + [lib(4020, 3090, 0, [pad('RECT', 4020, 3090, 2, 2), 'SVGNODE~' + json.dumps({'nodeType': 1, 'layerid': '19', 'attrs': {'title': 'nothing', 'c_etype': 'other'}})], ref='M9')])
f('noedge', ['TRACK~1~1~GND~4010 3010 4050 3010~a~0'])
f('empty', [])
f('six', BOX, inner=4)
f('odd', BOX, inner=1)
f('own_origin', BOX, head={'x': '4020.5', 'y': '-10'})
f('number_head', BOX, head={'x': 4020, 'y': 3000, 'docType': 3})
f('schematic', BOX, head={'docType': '1'}); f('footprint', BOX, head={'docType': '4'})
open(D + 'wrapped.json', 'w').write(json.dumps({'success': True, 'result': {'dataStr': doc(BOX)}})); open(D + 'inside.json', 'w').write(json.dumps({'dataStr': doc(BOX)})); open(D + 'astext.json', 'w').write(json.dumps({'dataStr': json.dumps(doc(BOX))}))
open(D + 'broken.json', 'w').write('{"head":'); open(D + 'other.json', 'w').write('{"a": 1}'); open(D + 'list.json', 'w').write('[1, 2]'); open(D + 'nothing.json', 'w').write('')
f('badnum', BOX + ['TRACK~wide~1~GND~4010 3010 4050 3010~a~0']); f('badpath', BOX + ['SOLIDREGION~1~~Q 1 2~solid~r']); f('short', BOX + ['PAD~RECT~1', 'VIA', 'LIB~1', 'TEXT~L', 'WHAT~1', '']); f('badshape', {'a': 1}); f('nolayers', BOX, layers=[])
for i, width in enumerate(['\t1', '\r1', '\n1', '\v1', '\f1', ' 1', '1 ', '1\t', '1x', '1e', '-', '.', '1e+', '+1', '.5', '1.', '1e-1', '1.2.3', '1e999']):
    f(f'width_{i}', BOX + [f'TRACK~{width}~1~GND~4010 3010 4050 3010~a~0'])
# Exact subnormals are accepted. A rounded result near zero can signal ERANGE.
tiny = ['1e-999', '1e-320', '1e-310', '1e-308', '0e-999', '-0.000E-321', '+1e-307',
        '2.2250738585072014e-308', '2.2250738585072013e-308', '2.2250738585072012e-308',
        '2.225073858507201e-308', '-1e-315', '0.' + '0' * 325 + '1', '0e999',
        f'{5**1074}e-1074', f'{5**1023}e-1023', f'{(2**54-1)*5**1076}e-1076']
for i, width in enumerate(tiny):
    f(f'tiny_{i}', BOX + [f'TRACK~{width}~1~GND~4010 3010 4050 3010~a~0'])
hex_widths = ['0x1', '+0X1.F', '  -0x.8p1', '\t0xaP-3', '0x1.', '0X.4', '0x1e-2', '0x1e',
              '0x1.2p+1', '0x', '0X.', '0x.p0', '0x1p', '0x1p+', '0x1x', '0x1p2 ', '0x1.2.3',
              '0x1p-1074', '0x1p-1075', '0x1p-1022', '0x1.fffffffffffffp-1023',
              '0x1.fffffffffffffcp-1023', '0x0p99999', '-0x0p-99999', '0x1p+1024',
              '0x1.00000000000008p0', '0x1.0000000000000801p0', '0x000000000000000000.0fp4']
for i, width in enumerate(hex_widths):
    f(f'hex_{i}', BOX + [f'TRACK~{width}~1~GND~4010 3010 4050 3010~a~0'])
def z(name, *members):
    with zipfile.ZipFile(D + name + '.zip', 'w', zipfile.ZIP_DEFLATED) as a:
        for n, d in members: a.writestr(n, d)
B, S = json.dumps(doc(BOX)), json.dumps(doc([], head={'docType': '1'}))
z('board', ('PCB_a.json', B)); z('both', ('SCH_a.json', S), ('x/PCB_a.json', B)); z('two', ('b.json', B), ('a.json', B)); z('none', ('SCH.json', S), ('note.txt', 'x')); z('hollow')
inner = io.BytesIO()
with zipfile.ZipFile(inner, 'w') as a: a.writestr('PCB.json', B)
z('nested', ('in.zip', inner.getvalue()))
f('mapped', BOX); open(D + 'mapped.map', 'w').write('{"TopLayer": "F.Cu"}'); MAPS['mapped'] = D + 'mapped.map'


# What is odd about a file: a record with a word too few or another one, lists and words of another kind. SWEEP=1 has them, ONLY picks by name.
RECORDS = {
    'track': 'TRACK~1~1~GND~4010 3010 4050 3010 4060 3020~a~0', 'line': 'TRACK~1~3~~4010 3010 4050 3010~a~0', 'circle': 'CIRCLE~4040~3080~5~0~1~c2~0~~GND', 'rect': 'RECT~4040~3100~10~5~1~r2~0~1~none~~GND~',
    'arc': 'ARC~1~1~GND~M 4010 3020 A 10 10 0 0 1 4020 3030~~a~0', 'dim': 'DIMENSION~3~M 4010 3010 L 4050 3010 M 4010 3005 L 4010 3015~d~6~0~~1', 'region': f'SOLIDREGION~1~GND~{REGION}~solid~r~~~~0', 'cutout': f'SOLIDREGION~11~~{REGION}~npth~r~~~~0',
    'pour': pour(4010, fills='[["M 4011 3011 L 4029 3011 L 4029 3029 L 4011 3029 Z"]]'), 'text': 'TEXT~L~4010~3020~0.6~30~0~3~~4.5~Words~M 0 0~~t~', 'via': 'VIA~4020~3070~2.4~GND~0.6~v1~0', 'hole': 'HOLE~4040~3070~1.4764~h1~0',
    'pad': pad('OVAL', 4060, 3065, 8, 4, 11, 'B', '4', '1', length='3', rot=15), 'flat': pad('RECT', 4060, 3065, 8, 4, 1, 'B'), 'shaped': pad('POLYGON', 4060, 3065, 8, 4, 1, 'B', pts='4056 3063 4064 3063 4064 3067 4056 3067', rot=30)}
ODD_WORDS = ['', 'x', '-5', '0', '7', '11', '1e9', '-1e9', '1e400', 'nan', ' 2 ', '4020 3000']
PATHS = ['', ' ', 'M', 'Z', 'M 4010 3010', 'M 4010 3010 Z', 'M 4010 3010 L 4030 3010', 'M 4010 3010 L 4030 3010 Z', 'L 4010 3010 4030 3010 4030 3030 Z', '4010 3010 4030 3010 4030 3030', 'M 4010 3010 L 4030 3010 4030 3030', 'M 4010 3010 L 4030 3010 4030', 'M 4010 3010 L 4030 3010 L 4030 3030 Z Z',
    'M 4010 3010 L 4030 3010 L 4030 3030 Z L 4040 3010 4050 3020 4060 3060', 'M 4010 3010 A 10 10 0 0 1 4030 3010 Z', 'M 4010 3010 A 10 10 0 0 1 4030 3010 A 10 10 0 0 1 4010 3010', 'M 4010 3010 A 10 10 0 1 0 4030 3010 10 10 0 1 0 4010 3010 Z', 'A 10 10 0 0 1 4030 3010', 'M 4010 3010 A 10 10 0 0 1 4010 3010 Z', 'M 4010 3010 A 0 0 0 0 1 4030 3010',
    'M 4010 3010 A 10 10 0 0 1 4030', 'M 4010 3010 C 4015 3000 4025 3000 4030 3010', 'M 4010 3010 C 4015 3000 4025 3000 4030 3010 Z', 'M 4010 3010 C 4015 3000', 'M 4010 3010 L 4030 3010 L 4030 3030 L 4010 3030 Z M 4050 3010 L 4070 3010 L 4070 3030 Z', 'M 4010 3010 H 4030 V 3030 Z', 'm 4010 3010 l 4030 3010 4030 3030 z', 'M 4010,3010,L,4030,3010 4030,3030Z',
    'M 1e9 3010 L 4030 3010 L 4030 3030 Z', 'M 99999999 3010 L 4030 3010 L 4030 3030 Z', 'M -5 -5 L 5 -5 L 5 5 Z', 'M 1.2.3 3010 L 4030 3010', 'M 4010 3010 L 4010 3010 L 4010 3010 Z', 'M 4010 3010 L 4030 3030 L 4030 3010 L 4010 3030 Z', REGION, ROUND, CURVE]
ODD = []
def odd(name, shapes, **more): ODD.append((f'odd_{name}', json.dumps(doc(shapes, **more))))
for kind, r in RECORDS.items():
    w = r.split('~')
    for inside in (False, True):
        put = lambda row: BOX + ([lib(4060, 3055, 30, [row])] if inside else [row])
        tag = f'{kind}{"_in" * inside}'
        for i in range(1, len(w)):
            for k, x in enumerate(ODD_WORDS): odd(f'{tag}_{i}_{k}', put('~'.join(w[:i] + [x] + w[i + 1:])))
            odd(f'{tag}_cut{i}', put('~'.join(w[:i])))
        odd(f'{tag}_more', put(r + '~1~2~3~4~5~6~7'))
        at = {'arc': 4, 'dim': 2, 'region': 3, 'cutout': 3, 'pour': 4, 'track': 4, 'shaped': 10}.get(kind)
        if at:
            for k, x in enumerate(PATHS): odd(f'{tag}_path{k}', put('~'.join(w[:at] + [x] + w[at + 1:])))
        if kind == 'pour':
            for k, x in enumerate([[], [[]], {}, 5, '5', None, 'M 1 1', [5], [None], [True], ['M 4011 3011 L 4029 3011 L 4029 3029 Z'], [{}], [{'a': REGION}], {'a': [REGION]}, [[5]], [[None]], [['']], [['M']], [['M 4011 3011']], [['M 4011 3011 L 4029 3011']], [[REGION], 5], [[ROUND]], [[ROUND, CURVE]], [[REGION, REGION]], [[REGION + ' ' + ROUND]], [[[REGION]]]]):
                odd(f'{tag}_fill{k}', put('~'.join(w[:10] + [json.dumps(x)] + w[11:])))
NODE = {'gId': 'g', 'nodeName': 'path', 'nodeType': 1, 'layerid': '3', 'attrs': {'d': REGION}}
MODEL = json.loads(body(4060, 3055).split('~', 1)[1])
for inside in (False, True):
    put = lambda *rows: BOX + ([lib(4060, 3055, 30, list(rows))] if inside else list(rows))
    tag = 'in_' * inside
    for name, node in [('node', NODE), ('model', MODEL)]:
        for key in ('nodeType', 'layerid', 'attrs'):
            odd(f'{tag}{name}_{key}_gone', put('SVGNODE~' + json.dumps({k: v for k, v in node.items() if k != key})))
            for k, x in enumerate([None, True, 1, 1.9, -3, 2, 0, 1e20, '', '1', 'x', [], [1], {}, {'d': 5}, {'d': None}, {'a': []}, {'a': {}}]): odd(f'{tag}{name}_{key}_{k}', put('SVGNODE~' + json.dumps({**node, key: x})))
        for k, x in enumerate(['', '5', '[]', '[1]', 'null', '{', '{}', '"x"', '{"nodeType": 1} 5', '\ufeff' + json.dumps(node), json.dumps(node)[:-1], json.dumps(node) + ' ', '{"nodeType": 1, "nodeType": 2, "layerid": "3", "attrs": {}}', "{'a': 1}", '{"a": 01}', '{"a": "\\x"}', '[1, 2', 'nul', '{"a" 1}', '{"a": 1,}', '[,]', '{"a": "b']):
            odd(f'{tag}{name}_text{k}', put('SVGNODE~' + x))
    for k, x in enumerate(PATHS): odd(f'{tag}node_path{k}', put('SVGNODE~' + json.dumps({**NODE, 'attrs': {'d': x}})))
    for key in ['c_etype', 'title', 'uuid', 'c_width', 'c_height', 'c_origin', 'c_rotation', 'z']:
        for k, x in enumerate([None, '', 'x', '5', '1,2', '1,2,3', ' 4 , 5 ', '4 ,5', '1,,2', 'a,b', '-1,-2,1e9', '1e400', 'a/b\\c:d|e\t"', '${VAR}', 7]): odd(f'{tag}model_{key}_a{k}', put('SVGNODE~' + json.dumps({**MODEL, 'attrs': {a: b for a, b in {**MODEL['attrs'], key: x}.items() if x is not None or a != key}})))
W = lib(4060, 3055, 30, [pad('RECT', 4058, 3055, 4, 6, 1, 'A')]).split('#@$')
H = W[0].split('~')
for i in range(1, 9):
    for k, x in enumerate(ODD_WORDS + ['package`', 'package`a`package`b', '`x', 'package', 'package`a\tb`x']): odd(f'part_{i}_{k}', BOX + ['#@$'.join(['~'.join(H[:i] + [x] + H[i + 1:])] + W[1:])])
    odd(f'part_cut{i}', BOX + ['#@$'.join(['~'.join(H[:i])] + W[1:])])
odd('part_in_part', BOX + [lib(4060, 3055, 30, ['LIB~4070~3055~package`In`~0~~g~1', pad('RECT', 4058, 3055, 4, 6, 1, 'A')])])
odd('part_lines', BOX + ['\n'.join(W)])
odd('part_bare', BOX + ['LIB', 'LIB~', 'LIB~1~2', 'LIB~1~2~3'])
YARD_WORDS = ['${VAR}', '${REFERENCE}', 'a ${REFERENCE} b', '${VALUE}', '${DNP}', '${FOOTPRINT_NAME}', '${LAYER}', '${CURRENT_DATE', '$${X}', '@{1+1}', '${REFERENCE:x}', '${VAR}\\nx', '${ERC_ERROR x}', '${PROJECTNAME}', '${NET_NAME(1)}', '${R9:VALUE}']
for k, (face, words) in enumerate([(face, words) for face in ('', 'No Such Font') for words in YARD_WORDS]):
    for layer in (13, 3): odd(f'yard_{k}_{layer}', BOX + [lib(4060, 3055, 90, [pad('RECT', 4058, 3055, 2, 2), f'TEXT~L~4060~3020~0.6~0~0~{layer}~~4.5~{words}~M 0 0~~t~{face}'])])
for k, rows in enumerate([['1~a'], ['1~a~b~c~d'], ['1~a~b~c~d~e'], ['x~a~b~c~d~e'], ['1~~~~~true'], ['1~a"b~~~~true'], ['21~In~~~~true', '50~In30~~~~true'], ['52~x~~~~true'], ['60~x~~~~true'], ['-1~x~~~~true'], ['1~Top~~~~true', '1~Else~~~~true'], ['1~B.Cu~~~~true', '2~F.Cu~~~~true'], ['3~Silk~~~~true', '12~a\nb~~~~true'],
        ['21~a~~~~true', '23~b~~~~true', '22~c~~~~true'], ['51~x~~~~true'], [''], [5], [None], 5, None, {}, {'a': '1~a~b~c~d~e'}, 'x', ['32~x~~~~true'], ['47~x~~~~true']]):
    odd(f'layers_{k}', BOX + ['TRACK~1~21~~4010 3030 4050 3030~a~0'], layers=rows if rows is not None else {'x': None})
for key in ('x', 'y', 'docType', 'editorVersion', 'title', 'c_para', 'description'):
    for k, x in enumerate([None, True, 3, '3', 3.9, '3.9', 'x', '', [], {}, {'a': 1}, {'a': 'b'}, 1e10, '1e10', '5x']): odd(f'head_{key}_{k}', BOX, head={key: x})
for key in ('docType', 'canvas', 'title', 'shape', 'dataStr', 'DRCRULE', 'c_para', 'uuid'):
    for k, x in enumerate([None, True, 3, '3', 'x', [], {}, [1], ['x'], {'a': 1}, {'Default': 5}, {'Default': {}}, {'Default': {'trackWidth': '5', 'clearance': -5, 'viaHoleD': 1e9, 'viaHoleDiameter': 0}}, {'Default': [1]}, '{"head": 1}']):
        ODD.append((f'odd_doc_{key}_{k}', json.dumps({**doc(BOX), key: x})))
for k, x in enumerate([5, [], {}, None, 'x', {'docType': 3}, {'docType': '14'}, {'docType': '4'}, {'docType': 'x3'}, {'docType': '03'}, {'docType': ' 3'}, {'docType': '3 '}]): ODD.append((f'odd_heads_{k}', json.dumps({**doc(BOX), 'head': x})))
for k in ('layers', 'shape', 'head'): ODD.append((f'odd_no_{k}', json.dumps({a: b for a, b in doc(BOX).items() if a != k})))
for k, t in enumerate(['\ufeff' + B, B + ' x', B[:-1], B.replace('"3"', '"\\u0033"'), B.replace('"head"', '"head": {}, "head"', 1), B.replace('TRACK', '\\u0054RACK'), B.replace('~o1~', '~\\ud800~'), B.replace('~o1~', '~\x01~'), ' \n' + B, B.replace('"3000"', '3000.'), B.replace('"3000"', '1e999'), '[' * 300 + ']' * 300]):
    ODD.append((f'odd_json_{k}', t))
if os.environ.get('SWEEP'):
    for n, t in ODD: open(f'{D}{n}.json', 'w').write(t)

def load(cli, file, side):
    n = os.path.basename(file).rsplit('.', 1)[0]; d = f'{ROOT}/{side}/{n}'; os.makedirs(d, exist_ok=True)
    r = subprocess.run([cli, 'pcb', 'import', file, '-o', f'{side}/{n}/{n}.kicad_pcb', '--report-format', 'json', '--report-file', f'{side}/{n}/r.json'] + (['--layer-map', MAPS[n]] if n in MAPS else []),
                       cwd=ROOT, env=dict(os.environ, BLOOD_KICAD_BRIDGE='/nonexistent'), capture_output=True, text=True, timeout=300)
    said = re.sub(r'(?m)^\d{1,2}:\d\d:\d\d(?: [AP]M)?: ', '', (r.stdout + r.stderr).replace(f"'{side}/", "'"))
    return r.returncode, said, open(d + '/r.json').read() if os.path.exists(d + '/r.json') else None, f'{d}/{n}.kicad_pcb'

def one(file):
    n = os.path.basename(file)
    ours, theirs = load(CLI, file, 'ours'), load(KICAD, file, 'kicad')
    if deferred(ours[0], ours[1]): return n, f'left to KiCad ({theirs[0]}) {theirs[1].splitlines()[-1][:110] if theirs[1].strip() else ""}'
    # Where KiCad comes to a crash there is nothing to compare with.
    if theirs[0] < 0 and ours[0] in (0, 3): return n, 'same, where KiCad crashes'
    if ours[:3] != theirs[:3]: return n, f'DIFFERS: {ours[0]} {ours[1]!r}\n  KiCad: {theirs[0]} {theirs[1]!r}'
    if ours[0]: return n, 'same'
    # Of a pad shape without a point KiCad leaves out the opening words, and then can't read its own file. Put them back.
    folder = os.path.dirname(theirs[3])
    for p in [theirs[3]] + [os.path.join(a, x) for a, _, c in os.walk(folder) for x in c if x.endswith('.kicad_mod')]:
        text = open(p, encoding='utf-8').read(); whole = re.sub(r'\(primitives\s+\(width', '(primitives (gr_poly (pts) (width', text)
        if whole != text: open(p, 'w', encoding='utf-8').write(whole)
    out = subprocess.run([sys.executable, HERE + '/import_diff.py', ours[3], theirs[3]], capture_output=True, text=True).stdout.strip()
    return n, 'same' if out == 'same' else 'DIFFERS\n' + out[:1500]

files = GIVEN or [D + f for f in sorted(os.listdir(D)) if not f.endswith('.map') and re.search(os.environ.get('ONLY', ''), f)]
with ThreadPoolExecutor(int(os.environ.get('P', '3'))) as pool: rows = list(pool.map(one, files))
for n, r in rows: print(f'{n}: {r}')
same = sum(r.startswith('same') for _, r in rows); left = sum(r.startswith('left') for _, r in rows)
print(f'{same} of {len(rows)} the same, {left} left to KiCad')
sys.exit(same + left != len(rows))
