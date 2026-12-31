"""Compares the clearance findings of DRC with KiCad's on random boards of vias, pads, tracks, drawings and filled zones that lie too close.
copper_drc_oracle.py KICAD_CLI OURS BOARDS SEED. OURS is a build of kicad_cli.main.main. DUMP=dir keeps the boards.
Every board is checked twice, with and without --all-track-errors. Findings are compared by type, items, words, layer and place (to 2 um).
KiCad 11 never looks at two pads on inner layers when F.Cu is shared as well and their sizes or rings differ from layer to layer: it asks for the first of all
shared layers there. Ours does, and those findings are counted by themselves."""
import collections, json, os, random, re, subprocess, sys, tempfile, uuid
from concurrent.futures import ThreadPoolExecutor
KINDS = ('clearance', 'hole_clearance', 'shorting_items', 'tracks_crossing')
ROOT = os.environ.get('DUMP') or tempfile.mkdtemp(); CELL = 7
HEAD = '(kicad_pcb (version 20261031) (generator "pcbnew") (general (thickness 1.6)) (paper "A2") (layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal) (1 "F.Mask" user) (3 "B.Mask" user) (25 "Edge.Cuts" user)) (setup)\n'
def board(r):
    n = lambda a, b: round(r.uniform(a, b), 3); one = r.choice; ident = lambda: str(uuid.UUID(int=r.getrandbits(128), version=4)); net = lambda: one(['(net "A")', '(net "B")', '(net "C")', '']); out = []
    rings = lambda: one(['', '', '', ' (remove_unused_layers yes) (keep_end_layers yes)', ' (remove_unused_layers yes) (keep_end_layers no)', ' (remove_unused_layers no)'])
    def stack(pad):
        # The size of a pad has two numbers.
        ring = lambda l: '(layer "%s" %s)' % (l, '(shape circle) (size %g %g)' % ((n(.5, 1.2),) * 2) if pad else '(size %g)' % n(.5, 1.2)); u = r.random()
        return '' if u < .75 else ' (padstack (mode front_inner_back) %s %s)' % (ring('Inner'), ring('B.Cu')) if u < .87 else ' (padstack (mode custom) %s %s %s)' % (ring('In1.Cu'), ring('In2.Cu'), ring('B.Cu'))
    for q in range(20):
        cx, cy = CELL * (q % 5), CELL * (q // 5); near = lambda d: (round(cx + n(-d, d), 3), round(cy + n(-d, d), 3))
        for _ in range(r.randint(1, 3)):
            kind, span = one([('', '"F.Cu" "B.Cu"')] * 4 + [(' blind', '"F.Cu" "In1.Cu"'), (' blind', '"In1.Cu" "B.Cu"')])
            out.append('(via%s (at %g %g) (size %g) (drill 0.4)%s (layers %s)%s %s (uuid "%s"))' % (kind, *near(1.3), n(.6, 1), rings(), span, stack(False), net(), ident()))
        for _ in range(r.randint(0, 2)):
            a = near(1.5); b = near(2); out.append('(segment (start %g %g) (end %g %g) (width %g) (layer "%s") %s (uuid "%s"))' % (*a, *b, n(.1, .3), one(['F.Cu', 'F.Cu', 'In1.Cu', 'In2.Cu', 'B.Cu']), net(), ident()))
        pads = ''
        for k in range(r.randint(1, 3)):
            hole = r.random() < .6; w = n(.8, 1.4)
            pads += '(pad "%d" %s %s (at %g %g) (size %g %g)%s (layers %s)%s%s %s (uuid "%s"))' % (k, 'thru_hole' if hole else 'smd', one(['circle', 'rect', 'oval']), n(-1.5, 1.5), n(-1.5, 1.5), w, w, ' (drill 0.5)' if hole else '', '"*.Cu" "*.Mask"' if hole else one(['"F.Cu" "F.Mask"', '"B.Cu" "B.Mask"']), rings() if hole else '', stack(True) if hole else '', net(), ident())
        out.append('(footprint "t:X" (layer "F.Cu") (uuid "%s") (at %g %g) %s)' % (ident(), cx, cy, pads))
        if r.random() < .4: out.append('(gr_line (start %g %g) (end %g %g) (stroke (width 0.2) (type solid)) (layer "%s") %s (uuid "%s"))' % (*near(1.5), *near(1.5), one(['F.Cu', 'B.Cu']), net(), ident()))
        # Zones as they were filled: one beside, across or inside the other.
        if r.random() < .5:
            box = lambda x, y, w, h: '(pts (xy %g %g) (xy %g %g) (xy %g %g) (xy %g %g))' % (x, y, x + w, y, x + w, y + h, x, y + h)
            lay = one(['F.Cu', 'In2.Cu']); x, y = cx + 2.2, cy + 2.2
            for name, shape in (('A', box(x, y, 2, 2)), ('B', box(*one([(x + .5, y + .5, .8, .8), (x + 2.05, y, .4, 1), (x + 1.5, y + 1, 1, .5), (x + 2.4, y, .3, 1)])))):
                out.append('(zone (net "%s") (layer "%s") (uuid "%s") (hatch edge 0.5) (connect_pads (clearance 0.2)) (min_thickness 0.1) (fill yes (thermal_gap 0.3) (thermal_bridge_width 0.3)) (polygon %s) (filled_polygon (layer "%s") %s))' % (name, lay, ident(), shape, lay, shape))
    r.shuffle(out)
    return HEAD + '\n'.join(out) + ')'
def found(cli, d, name, text, every):
    g = '%s/%s.kicad_pcb' % (d, name); open(g, 'w').write(text); open('%s/%s.kicad_pro' % (d, name), 'w').write('{}'); j = '%s/%s%d.json' % (d, name, every)
    o = subprocess.run([cli, 'pcb', 'drc', '--severity-all', '--format', 'json', '-o', j, g] + ['--all-track-errors'] * every, capture_output=True, text=True)
    if not os.path.exists(j): return None
    out = collections.Counter()
    for v in json.load(open(j))['violations']:
        if v['type'] in KINDS: out[v['type'], v['description'], v.get('layer', ''), tuple(i['uuid'] for i in v['items']), *(round(v['pos'][k], 3) if 'pos' in v else 0 for k in 'xy')] += 1
    return out
def one(k):
    d = '%s/%d_%d' % (ROOT, S, k); os.makedirs(d, exist_ok=True); text = board(random.Random(S * 100000 + k)); out = []
    for every in (0, 1):
        a, b = found(K, d, 'k', text, every), found(O, d, 'o', text, every)
        if a is None or b is None: out.append((every, None, 'no answer from ' + ('KiCad' if a is None else 'ours'))); continue
        close = lambda x, y: x[:4] == y[:4] and abs(x[4] - y[4]) < .0021 and abs(x[5] - y[5]) < .0021
        x, y = list((a - b).elements()), list((b - a).elements())
        for v in list(x):
            w = next((w for w in y if close(v, w)), None)
            if w: x.remove(v); y.remove(w)
        pads = {m for m in re.findall(r'\(pad .*?\(uuid "([^"]+)"\)\)', text)}; hidden = [v for v in y if v[2].startswith('In') and set(v[3]) <= pads]
        out.append((every, sum(a.values()), x, [v for v in y if v not in hidden], len(hidden)))
    return k, out
if __name__ == '__main__':
    K, O, N, S = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4]); total = [0, 0]; bad = [0, 0]; unseen = 0; kinds = collections.Counter()
    with ThreadPoolExecutor(4) as ex:
        for k, out in ex.map(one, range(N)):
            for every, n, *rest in out:
                if n is None: print(k, every, *rest); continue
                total[every] += n; unseen += rest[2]; bad[every] += len(rest[0]) + len(rest[1])
                for who, vs in zip(('KiCad only', 'ours only'), rest):
                    for v in vs:
                        kinds[every, who, v[0]] += 1
                        if kinds[every, who, v[0]] <= 3: print(k, 'all' if every else 'first', who, *v)
    print(N, 'boards; default:', total[0], 'findings', bad[0], 'differ; all track errors:', total[1], 'findings', bad[1], 'differ;', unseen, 'on inner pads that KiCad does not look at'); print(dict(kinds))
