"""Where a differential pair starts and ends in KiCad's editor, and where its two vias go, for many clicks on one board.

live_pair_clicks.py KICAD DIR SEED OUT.json [SCREEN] [MODE] [micro|blind]

DIR must not exist. Every cell has the two nets of one pair with pads, tracks or vias to start from and maybe some to end on.
A pair is started with 6 and ended with a click and Esc, since End may add a short piece to a pair that ends free; in one case of three V puts two vias at its end. MODE is KiCad's: 2 walks
around (the usual), 1 shoves, 0 marks what is in the way. With `micro` or `blind` the board has four layers, and every pair
ends on two micro vias down to In1.Cu or two blind ones down to In2.Cu, with copper of other nets on the layers below. OUT.json has for each {layer, from, from_grid, start, to, to_grid, end,
vias, lines, kind}: the places of the mouse, the grid points nearest to them, and in `start`, `end`, `vias` and `lines` one entry
for each half, or null. `lines` has all corners from start to end, and `faults` (added by --judge) what KiCad's rules check says about them. OUT.kicad_pcb is the board before. The app's test `pairs_start_and_end_as_in_kicad`
reads both."""
import sys, os, json, re, time, random, math
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__))); import live_drag as L

N = L.COLS * L.ROWS
PAD = '(footprint "T:P" (layer "F.Cu") (uuid "UUID") (at %{},{}%) (attr smd) (pad "1" smd rect (at 0 0) (size {} {}) (layers "F.Cu") {} (uuid "PADID")))'
TRACK = '(segment (start %{},{}%) (end %{},{}%) (width 0.2) (layer "F.Cu") {} (uuid "UUID"))'
VIA = '(via (at %{},{}%) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") {} (uuid "UUID"))'
NETS = '(net NET "NAME")', '(net OTHER "NAME")'


DOWN = {'micro': (4, ('ctrl', 'v')), 'blind': (6, ('alt', 'shift', 'v'))}  # KiCad's number of the layer that the vias go to, and the key.


def cases(seed, sort=None):
    r = random.Random(seed); out = []
    for i in range(N):
        what = i % 7; extra = [TRACK.format(4, 9, 5, 9, NETS[1])]; near = lambda p, far=0.12: [round(p[0] + r.uniform(-far, far), 3), round(p[1] + r.uniform(-far, far), 3)]
        def put(kind, at, apart, back, turned):
            """two of one kind around a place; the one at the first place is of the first net unless `back`"""
            spots = [[at[0], at[1] - apart / 2], [at[0], at[1] + apart / 2]] if not turned else [[at[0] - apart / 2, at[1]], [at[0] + apart / 2, at[1]]]
            size = {0.45: (0.6, 0.2), 0.65: (0.6, 0.35)}.get(apart, (1, 0.6))  # With 0.2 mm or more between them.
            for p, net in zip(spots, NETS[::-1] if back else NETS):
                p[:] = [round(v, 6) for v in p]
                if kind == 'pad': extra.append(PAD.format(*p, *(size if not turned else size[::-1]), net))
                elif kind == 'via': extra.append(VIA.format(*p, net))
                else: extra.append(TRACK.format(*((p[0] - 1.5, p[1]) if at[0] < 6 else (p[0] + 1.5, p[1])) if not turned else (p[0], p[1] - 1.5), *p, net))
            return spots
        def pick(): kind = r.choice(['pad', 'pad', 'via', 'track']); return kind, r.choice([1, 1, 1.5] if kind == 'via' else [0.45, 0.65, 1, 1.27])
        a = [3, r.choice([4, 4.5, 5])]; b = [9, r.choice([4, 5, 6])]; back = r.random() < 0.5
        kind, apart = pick(); s = put(kind, a, apart, back, r.random() < 0.2); start = r.choice(s)
        end = b
        # Four cases of seven end on the pair's own copper, half of them the other way around; one has only one net there.
        if what in (1, 2, 3, 4): kind, apart = pick(); end = r.choice(put(kind, b, apart, back ^ (what == 4), what == 3))
        if what == 5: extra.append(PAD.format(*b, 1, 0.6, r.choice(NETS)))
        if sort:
            # Below the vias, which must not mind it, and beside them on a layer that they reach.
            under = '(segment (start %7,{0}%) (end %11,{0}%) (width 0.2) (layer "{1}") (net THIRD "NAME") (uuid "UUID"))'
            if kind != 'via' or what not in (1, 2, 3, 4): extra.append(under.format(b[1], 'In2.Cu' if sort == 'micro' and i % 2 else 'B.Cu'))
            extra.append(under.format(b[1] + r.choice([0.7, 0.9, 1.2, -0.7, -0.9, -1.2]), 'In1.Cu'))
        out.append({'pts': [[1, 9], [2, 9]], 'seg': 0, 'pair': True, 'extra': extra, 'from': near(start), 'to': near(end), 'what': what, 'via': bool(sort) or i % 3 == 2})
    return out


def main(kicad, d, seed, out, screen=78, mode=2, sort=None):
    d = os.path.abspath(d); os.makedirs(d); todo = cases(int(seed), sort); f = d + '/t.kicad_pcb'; n = [0]
    def number(_): n[0] += 1; return L.uid(5000, n[0])
    text = re.sub('PADID', number, L.board(todo)); names = {m[1]: m[2] for m in re.finditer(r'\(net (\d+) "([^"]*)"\)\n', text)}
    # Pads say the name of their net, tracks and vias only its number.
    text = re.sub(r'\(net (\d+) "[^"\n]*"\) \(uuid "%08x' % 5001, lambda m: '(net %s "%s") (uuid "%08x' % (m[1], names[m[1]], 5001), text)
    text = re.sub(r'(\((?:segment|via) .*?)\(net (\d+) "[^"]*"\)', r'\1(net \2)', text)
    open(f, 'w').write(text); open(out[:-5] + '.kicad_pcb', 'w').write(text); before = os.stat(f).st_mtime_ns
    # Shift+V takes the layer pair that the project keeps.
    if sort: json.dump({'board': {'layer_pairs': [{'topLayer': 0, 'bottomLayer': DOWN[sort][0], 'enabled': True, 'name': 'down'}]}, 'meta': {'version': 3}}, open(d + '/t.kicad_pro', 'w'))
    L.config(d, {'mode': int(mode)}); c = d + '/config/10.99/pcbnew.json'; j = json.load(open(c)); j['editing'].update(magnetic_pads=2, magnetic_tracks=2); json.dump(j, open(c, 'w'))
    s = L.Screen(int(screen)); p = L.start(os.path.abspath(kicad), d, f, s); told = []
    try:
        for _ in range(200):
            time.sleep(0.25); w = [x for x in s.windows() if x[4] > 600]
            if w: break
        time.sleep(1); L.settled(p, 20); s.place(w[-1][0], 0, 0, L.W, L.H); s.focus(w[-1][0]); time.sleep(1); s.move(900, 700); s.key('home', wait=1); L.settled(p)
        bar = lambda: min(s.grab()[122][4 * 1000:4 * 1000 + 3]) > 200
        if sort: s.key('shift', 'v', wait=1); L.settled(p)
        spots = {}
        def view():
            now = bar()
            if now not in spots: s.move(900, 700, wait=0.2); spots[now] = L.find(s)
            return spots[now]
        for go, i in [(0, i) for i in range(3)] + [(1, i) for i in range(N)]:
            s.key('esc'); s.key('esc'); L.settled(p); ox, oy, k = view(); mouse = []
            for step, q in ((0, todo[i]['from']), (1, todo[i]['to'])):
                if step: ox, oy, k = view()  # A refusal puts a message over the canvas.
                q = L.place(i, q); x, y = round(ox + q[0] * k), round(oy + q[1] * k); mouse.append([(x - ox) / k, (y - oy) / k])
                s.move(x - 3, y, wait=0.05); L.settled(p); s.move(x, y, wait=0.08); L.settled(p)
                if step == 0: s.key('6', wait=0.1); L.settled(p)
                elif todo[i]['via']: s.key(*(DOWN[sort][1] if sort else ('v',)), wait=0.1); L.settled(p); s.move(x - 1, y, wait=0.05); s.move(x, y, wait=0.08); L.settled(p)
            if i in (1, 8): s.png('%s/lead%d.png' % (d, i))
            if go: s.button(1); s.button(0); L.settled(p); s.key('esc'); L.settled(p); time.sleep(0.05); told.append(mouse)
        s.move(900, 700); s.key('esc'); s.key('esc'); s.png(d + '/end.png'); s.key('ctrl', 's', wait=1)
        for _ in range(80):
            if os.stat(f).st_mtime_ns != before: break
            time.sleep(0.25)
        else: raise SystemExit('not saved, see %s/end.png' % d)
        time.sleep(0.5)
    finally: L.stop(p); s.close()
    read(todo, told, text, open(f).read(), out)


def read(todo, told, text, saved, out):
    """what was drawn in each cell. KiCad may give both halves the net of a pad that they touch, so they are told apart as two
    chains of tracks and vias, in the order of their starts from top left."""
    old = set(re.findall(r'\(uuid "([^"]+)"\)', text)); links, holes = {}, {}
    cell = lambda q: int(q[1] // (L.CH * 1e6)) * L.COLS + int(q[0] // (L.CW * 1e6))
    for own in L.tracks(saved).values():
        for t in own:
            if t[4] not in old: links.setdefault(cell(t[0]), []).append((t[0], t[1]))
    for x, y, net, id in L.vias(saved):
        if id not in old: holes.setdefault(cell((x, y)), []).append((x, y))
    grid = lambda q: [round(v * 2) / 2 for v in q]; mm = lambda q: [v / 1e6 for v in q]; rows = []
    for i, (a, b) in enumerate(told):
        chains = []; near = {}
        for t in links.get(i, []):
            near.setdefault(t[0], []).append(t[1]); near.setdefault(t[1], []).append(t[0])
            joined = [c for c in chains if t[0] in c or t[1] in c]; chains = [c for c in chains if c not in joined]
            one = {}
            for c in joined + [{t[0]: 1, t[1]: 1}]:
                for q, n in c.items(): one[q] = one.get(q, 0) + n
            chains.append(one)
        ends = [sorted((q for q, n in c.items() if n == 1), key=lambda q: math.dist(mm(q), a)) for c in chains]
        # A half that runs in a ring at its end has no loose one.
        ends = [e if len(e) == 2 else [min(c, key=lambda q: math.dist(mm(q), p)) for p in (a, b)] for e, c in zip(ends, chains)]
        drawn = len(chains) == 2 and all(len(e) == 2 for e in ends); vias = holes.get(i, [])
        if chains and not drawn or len(vias) not in (0, 2): print('note: cell', i, 'has', ends, vias)
        ends.sort(); order = [next((v for v in vias if v in c), None) for c in sorted(chains, key=lambda c: next(k for k, e in enumerate(ends) if e and e[0] in c))] if drawn else []
        def line(e):
            way = [e[0]]
            while way[-1] != e[1]:
                more = [q for q in near[way[-1]] if q not in way]
                if not more: return None
                way.append(more[0])
            return [mm(q) for q in way]
        rows.append({'layer': 'F.Cu', 'from': a, 'from_grid': grid(a), 'start': [mm(e[0]) for e in ends] if drawn else None, 'to': b, 'to_grid': grid(b),
                     'end': [mm(e[1]) for e in ends] if drawn else None, 'via': todo[i]['via'], 'vias': [mm(v) for v in order] if order and all(order) else None, 'lines': [line(e) for e in ends] if drawn else None, 'kind': todo[i]['what']})
    open(out, 'w').write('[\n' + ',\n'.join(json.dumps(r) for r in rows) + '\n]\n')
    print(len(rows), 'clicks,', sum(r['start'] is not None for r in rows), 'drawn,', sum(r['vias'] is not None for r in rows), 'with vias')


def renamed(rows, text, d, old):
    """adds what the nets say that KiCad gave out in DIR"""
    nets = {}; cell = lambda x, y: int(y // (L.CH * 1e6)) * L.COLS + int(x // (L.CW * 1e6)); saved = open(d + '/t.kicad_pcb').read(); changed = set()
    def of(text):
        # The net of each track and via by name, with its place. Before, they have only its number.
        names = {m[1]: m[2] for m in re.finditer(r'\(net (\d+) "([^"]*)"\)', text)}; out = {}
        for m in re.finditer(r'\((?:segment|via)\s.*?\((?:start|at) ([-\d.]+) ([-\d.]+)\).*?\(net (?:(\d+)|"([^"]*)")\).*?\(uuid "([^"]+)"\)', text, re.S):
            out[m[5]] = (names[m[3]] if m[3] else m[4], float(m[1]) * 1e6, float(m[2]) * 1e6)
        return out
    now = of(saved)
    for id, (net, x, y) in of(text).items():
        if id in now and now[id][0] != net: changed.add(cell(x, y))
    for net, tracks in L.tracks(saved).items():
        for t in tracks:
            if t[4] not in old: nets.setdefault(cell(*t[0]), set()).add(net)
    for i, r in enumerate(rows):
        if r['lines'] and len(nets[i]) == 1: r['faults'].append('one_net')
        if r['lines'] and i in changed: r['faults'].append('net_changed')


def judge(cli, out, d=None):
    """adds to each row in `faults` what KiCad's own rules check says about the pair on the board, or null without one. Each half
    has the net of the place that it starts from: KiCad gives a half that runs onto something else that one's net, which hides a short, and the check does so too. That is `one_net` here: in what KiCad
    saved in DIR, if that is given, both halves have the same net, and `net_changed` that copper from before has another one."""
    import subprocess, tempfile
    # What the vias are is in the name of the file.
    hole = {'micro': 'micro (at %.6f %.6f) (size 0.3) (drill 0.1) (layers "F.Cu" "In1.Cu")', 'blind': 'blind (at %.6f %.6f) (size 0.6) (drill 0.3) (layers "F.Cu" "In2.Cu")'}.get(
        os.path.basename(out)[:5], '(at %.6f %.6f) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu")')
    rows = json.load(open(out)); text = open(out[:-5] + '.kicad_pcb').read(); old = set(re.findall(r'\(uuid "([^"]+)"\)', text)); own = {}; more = []; n = 0
    for m in re.finditer(r'\((?:footprint|segment|via) [^\n]*', text):
        nets = re.findall(r'\(net (\d+)', m[0])
        for q in re.findall(r'\((?:at|start|end) ([-\d.]+) ([-\d.]+)\)', m[0]):
            if nets: own.setdefault((round(float(q[0]), 4), round(float(q[1]), 4)), nets[0])
    for i, r in enumerate(rows):
        for k, line in enumerate(r['lines'] or []):
            net = own.get(tuple(round(v, 4) for v in line[0]))
            if net is None: net = str(i + 1 if own[tuple(round(v, 4) for v in r['lines'][1 - k][0])] != str(i + 1) else i + 1 + N)
            for a, b in zip(line, line[1:]): n += 1; more.append('(segment (start %.6f %.6f) (end %.6f %.6f) (width 0.2) (layer "F.Cu") (net %s) (uuid "%s"))' % (*a, *b, net, L.uid(7000, n)))
            if r['vias']: n += 1; more.append('(via %s (net %s) (uuid "%s"))' % (hole % tuple(r['vias'][k]), net, L.uid(7000, n)))
    with tempfile.TemporaryDirectory() as t:
        end = text.rstrip().rindex(')'); open(t + '/t.kicad_pcb', 'w').write(text[:end] + '\n'.join(more) + '\n)\n')
        subprocess.run([cli, 'pcb', 'drc', '--format', 'json', '--severity-all', '-o', t + '/o.json', t + '/t.kicad_pcb'], check=True, stdout=subprocess.DEVNULL)
        found = json.load(open(t + '/o.json'))['violations']
    for i, r in enumerate(rows): r['faults'] = [] if r['lines'] else None
    if d: renamed(rows, text, d, old)
    for v in found:
        if v['type'] not in ('clearance', 'hole_clearance', 'hole_to_hole', 'shorting_items', 'tracks_crossing', 'holes_co_located') or all(q['uuid'] in old for q in v['items']): continue
        q = v['items'][0]['pos']; r = rows[int(q['y'] // L.CH) * L.COLS + int(q['x'] // L.CW)]
        if v['type'] not in r['faults']: r['faults'] = sorted(r['faults'] + [v['type']])
    open(out, 'w').write('[\n' + ',\n'.join(json.dumps(r) for r in rows) + '\n]\n')
    print(out, sum(bool(r['faults']) for r in rows), 'with a fault')


if sys.argv[1] == '--judge': judge(*sys.argv[2:])  # --judge KICAD-CLI OUT.json [DIR]
elif sys.argv[1] == '--again':  # --again DIR SEED OUT.json: reads what an earlier run saved once more
    d, seed, out = sys.argv[2:5]; was = json.load(open(out))
    read(cases(int(seed)), [(r['from'], r['to']) for r in was], open(out[:-5] + '.kicad_pcb').read(), open(d + '/t.kicad_pcb').read(), out)
else: main(*sys.argv[1:])
