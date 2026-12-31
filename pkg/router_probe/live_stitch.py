"""The vias of KiCad's stitching areas, from its editor's Rebuild All Generators, against ours.

live_stitch.py record KICAD DIR SEED OUT.kicad_pcb [SCREEN]   one board of 42 areas, poured by kicad-cli and rebuilt and saved by the editor
live_stitch.py compare PROBE OUT.kicad_pcb...                 the places of the vias in each area with ours

SEED below 100 fills the areas in a grid, from 100 on with Poisson discs, from 200 on along a guarded net. PROBE is router_probe.stitch.main.
Every area has pours, tracks, arcs, vias, pads, holes, drawings, keepouts and other nets' pours of its own in the way.
KICAD and what `record` needs are as for live_drag.py.
"""
import json, math, os, random, re, shutil, subprocess, sys, tempfile, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import live_drag as L

W, H, COLS, ROWS = 32, 26, 7, 6
CU = ['F.Cu', 'In1.Cu', 'In2.Cu', 'B.Cu']


def board(seed):
    r = random.Random(seed); n = 0
    def uid():
        nonlocal n; n += 1; return '%08x-0000-4000-8000-%012x' % (seed + 1, n)
    names = [''] + ['%s%d' % (k, i) for i in range(COLS * ROWS) for k in ('G', 'S', 'X')]; code = {s: i for i, s in enumerate(names)}
    o = ['(kicad_pcb (version 20250216) (generator "pcbnew") (generator_version "9.99") (general (thickness 1.6)) (paper "A1")',
         '(layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal) (1 "F.Mask" user) (3 "B.Mask" user) (5 "F.SilkS" user) (25 "Edge.Cuts" user)) (setup)']
    o += ['(net %d "%s")' % (i, s) for i, s in enumerate(names)]
    o.append('(gr_rect (start -1 -1) (end %d %d) (stroke (width 0.1) (type solid)) (fill no) (layer "Edge.Cuts") (uuid "%s"))' % (COLS * W + 1, ROWS * H + 1, uid()))
    gens = []
    for i in range(COLS * ROWS):
        x0, y0 = i % COLS * W + 2, i // COLS * H + 2; w, h = W - 4, H - 4
        def at(): return round(x0 + r.uniform(1, w - 1), r.choice([1, 3, 6])), round(y0 + r.uniform(1, h - 1), r.choice([1, 3, 6]))
        net = lambda k: '(net %d)' % code[k + str(i)]
        def area(net_name, layers, pts, more='', fill=True):
            k = net_name + str(i) if net_name else ''
            return '(zone (net %d) (net_name "%s") (layers %s) (uuid "%s") (hatch edge 0.5) (priority %d) (connect_pads%s (clearance %g)) (min_thickness 0.2)%s (fill%s (thermal_gap 0.3) (thermal_bridge_width 0.3)) (polygon (pts %s)))' % (
                code[k], k, ' '.join('"%s"' % l for l in layers), uid(), prio, r.choice(['', ' yes']), r.choice([0.2, 0.2, 0.35]), more, ' yes' if fill else '', ' '.join('(xy %g %g)' % p for p in pts))
        def blob(cx, cy, size, k):
            a0 = r.uniform(0, 6.28)
            return [(round(cx + size * r.uniform(.6, 1) * math.cos(a0 + 6.2832 * j / k), 4), round(cy + size * r.uniform(.6, 1) * math.sin(a0 + 6.2832 * j / k), 4)) for j in range(k)]
        prio = 0
        whole = [(x0, y0), (x0 + w, y0), (x0 + w, y0 + h), (x0, y0 + h)]
        two = r.sample(CU, 2)
        for l in CU:
            if l in two or r.random() < .5:
                ring = whole if r.random() < .6 else blob(x0 + w / 2, y0 + h / 2, 11, r.randint(5, 9))
                o.append(area('G', [l], ring))
        prio = 2
        if r.random() < .5: o.append(area('X', r.sample(CU, r.randint(1, 2)), blob(*at(), r.uniform(2, 5), r.randint(4, 7))))
        if r.random() < .5:
            no = r.choice(['allowed', 'not_allowed', 'not_allowed'])
            o.append(area('', r.sample(CU, 2), blob(*at(), r.uniform(1, 4), r.randint(4, 7)), ' (keepout (tracks allowed) (vias %s) (pads allowed) (copperpour %s) (footprints allowed))' % (no, r.choice(['allowed', 'not_allowed'])), False))
        guard = seed >= 200
        lay = lambda: r.choice(CU)
        for k in ['S'] * (r.randint(2, 5) if guard else r.randint(0, 5)) + ['X'] * r.randint(0, 4) + ['G'] * r.randint(0, 2):
            p, l, wd = at(), lay(), r.choice([0.15, 0.25, 0.5])
            for _ in range(r.randint(1, 4)):
                a = r.choice([0, 45, 90, 135, 180, 225, 270, 315, r.uniform(0, 360)]) * math.pi / 180; d = r.uniform(1, 9)
                q = (round(p[0] + d * math.cos(a), 6), round(p[1] + d * math.sin(a), 6))
                if not (x0 + .5 < q[0] < x0 + w - .5 and y0 + .5 < q[1] < y0 + h - .5): continue
                if r.random() < .2:
                    m = ((p[0] + q[0]) / 2 - (q[1] - p[1]) * .3, (p[1] + q[1]) / 2 + (q[0] - p[0]) * .3)
                    if x0 + .5 < m[0] < x0 + w - .5 and y0 + .5 < m[1] < y0 + h - .5:
                        o.append('(arc (start %.6f %.6f) (mid %.6f %.6f) (end %.6f %.6f) (width %g) (layer "%s") %s (uuid "%s"))' % (*p, *m, *q, wd, l, net(k), uid())); p = q; continue
                o.append('(segment (start %.6f %.6f) (end %.6f %.6f) (width %g) (layer "%s") %s (uuid "%s"))' % (*p, *q, wd, l, net(k), uid())); p = q
        for _ in range(r.randint(0, 6)):
            d = r.choice([.2, .3, .4]); kind, a, z = r.choice([('', 'F.Cu', 'B.Cu')] * 3 + [(' blind', 'F.Cu', 'In1.Cu'), (' blind', 'In1.Cu', 'In2.Cu')])
            o.append('(via%s (at %.6f %.6f) (size %g) (drill %g) (layers "%s" "%s") (free yes) %s (uuid "%s"))' % (kind, *at(), d * 2, d, a, z, net(r.choice('GSX')), uid()))
        if r.random() < .4: o.append('(gr_line (start %.4f %.4f) (end %.4f %.4f) (stroke (width 0.3) (type solid)) (layer "%s") (uuid "%s"))' % (*at(), *at(), lay(), uid()))
        if r.random() < .3: c = at(); o.append('(gr_circle (center %.4f %.4f) (end %.4f %.4f) (stroke (width 0.2) (type solid)) (fill %s) (layer "%s") (uuid "%s"))' % (*c, c[0] + r.uniform(.4, 2), c[1], r.choice(['yes', 'no']), lay(), uid()))
        if r.random() < .3: c = at(); o.append('(gr_rect (start %.4f %.4f) (end %.4f %.4f) (stroke (width 0.2) (type solid)) (fill %s) (layer "%s") (uuid "%s"))' % (*c, c[0] + r.uniform(.4, 3), c[1] + r.uniform(.4, 3), r.choice(['yes', 'no']), lay(), uid()))
        if r.random() < .3: o.append('(gr_poly (pts %s) (stroke (width 0.1) (type solid)) (fill yes) (layer "%s") (uuid "%s"))' % (' '.join('(xy %g %g)' % p for p in blob(*at(), 1.5, 5)), lay(), uid()))
        if r.random() < .3: o.append('(gr_text "Text %d" (at %.3f %.3f %g) (layer "F.Cu") (uuid "%s") (effects (font (size 1.2 1.2) (thickness 0.2))))' % (i, *at(), r.choice([0, 90, 30]), uid()))
        fx, fy = x0 + w / 2 + r.uniform(-6, 6), y0 + h / 2 + r.uniform(-5, 5); pads = []; turn = r.choice([0, 90, 45, 17])
        for k in range(r.randint(0, 7)):
            shape = r.choice(['circle', 'rect', 'oval', 'roundrect', 'trapezoid']); px, py = r.uniform(-6, 6), r.uniform(-5, 5); sx, sy = round(r.uniform(.6, 2), 3), round(r.uniform(.6, 2), 3)
            if shape == 'circle': sy = sx
            more = ' (roundrect_rratio 0.25)' if shape == 'roundrect' else ' (rect_delta 0 0.2)' if shape == 'trapezoid' else ''
            t = r.choice(['smd', 'smd', 'thru_hole', 'np_thru_hole'])
            if t == 'smd': pads.append('(pad "%d" smd %s (at %.4f %.4f %g) (size %g %g) (layers "%s")%s (net %d "%s") (uuid "%s"))' % (k, shape, px, py, turn + r.choice([0, 30]), sx, sy, r.choice(['F.Cu', 'B.Cu']), more, code[(q := r.choice('GGSX') + str(i))], q, uid()))
            elif t == 'thru_hole': pads.append('(pad "%d" thru_hole %s (at %.4f %.4f %g) (size %g %g) (drill %s) (layers "*.Cu")%s%s (net %d "%s") (uuid "%s"))' % (k, shape, px, py, turn, sx, sy, r.choice(['0.4', 'oval 0.5 0.3']), r.choice(['', '', ' (remove_unused_layers yes) (keep_end_layers %s)' % r.choice(['yes', 'no'])]), more, code[(q := r.choice('GGSX') + str(i))], q, uid()))
            else: pads.append('(pad "" np_thru_hole circle (at %.4f %.4f) (size 1 1) (drill 1) (layers "*.Cu") (uuid "%s"))' % (px, py, uid()))
        o.append('(footprint "a:b" (layer "F.Cu") (uuid "%s") (at %.4f %.4f %g) (property "Reference" "U%d" (at 0 0) (layer "F.SilkS") (uuid "%s") (effects (font (size 1 1) (thickness 0.15)))) (property "Value" "V" (at 0 1) (layer "F.SilkS") (uuid "%s") (effects (font (size 1 1) (thickness 0.15)))) %s)' % (uid(), fx, fy, turn, i, uid(), uid(), ' '.join(pads)))
        size = r.choice([.4, .5, .6, .8]); drill = round(size / 2, 3); pitch = r.choice([1, 1.27, 2, 2.5, 3.333333])
        ring = [(x0 + 1.5, y0 + 1.5), (x0 + w - 1.5, y0 + 1.5), (x0 + w - 1.5, y0 + h - 1.5), (x0 + 1.5, y0 + h - 1.5)] if r.random() < .4 else blob(x0 + w / 2, y0 + h / 2, 10, r.randint(3, 9))
        kind, span = r.choice([('', ('F.Cu', 'B.Cu'))] * 5 + [('blind ', ('F.Cu', 'In2.Cu'))])
        g = uid(); gens.append(g); off = (0, 0) if r.random() < .5 else (round(r.uniform(0, pitch), 4), round(r.uniform(0, pitch), 4))
        o.append('(generated (uuid "%s") (type via_stitch) (name "Via Stitching") (layer "F.Cu")%s (layout %d) (mode %d) (net_name "G%d") (origin (xy 0 0)) (origin_offset_x %g) (origin_offset_y %g) (outline (pts %s)) (pitch %g) (seed %d) (templates (template (name "via") (via %s(at 0 0) (size %g) (drill %g) (layers "%s" "%s") (free yes) (net 0) (uuid "%s")))) (members))' % (
            g, ' (guarded_net_name "S%d")' % i if guard else '', 2 if seed >= 100 and not guard else r.randint(0, 1), int(guard), i, *off, ' '.join('(xy %g %g)' % p for p in ring), pitch, r.choice([1234, r.randrange(1 << 31)]), kind, size, drill, *span, uid()))
    return '\n'.join(o) + ')\n'


def areas(text):
    """{area: its vias' places in nm}, and the board as it was before them"""
    vias = {}
    for m in re.finditer(r'\(via\s(.*?)\(uuid "([^"]*)"\)', text, re.S):
        p = re.search(r'\(at ([-\d.]+) ([-\d.]+)\)', m[1]); vias[m[2]] = tuple(round(float(v) * 1e6) for v in p.groups())
    out = {}
    for m in re.finditer(r'\(generated\s*\(uuid "([^"]*)"\)(.*?)\(members([^)]*)\)', text, re.S):
        out[m[1]] = sorted(vias[k] for k in re.findall(r'"([^"]+)"', m[3]))
    return out


def asks(text):
    """what each area of a board asks for, as Stitching of via_stitch.blood"""
    out = []; nm = lambda v: round(float(v) * 1e6); p = lambda t: {'x': nm(t[0]), 'y': nm(t[1])}
    for t in re.split(r'\(generated\s', text)[1:]:
        g = lambda k, d='0': (re.search(r'\(%s "?([^")]*)"?\)' % k, t) or [0, d])[1]; via = t[t.index('(template'):]
        size, drill = (nm(re.search(r'\(%s ([\d.]+)' % k, via)[1]) for k in ('size', 'drill')); span = re.search(r'\(layers "([^"]*)" "([^"]*)"\)', via).groups()
        out.append({'uuid': re.search(r'\(uuid "([^"]*)"', t)[1], 'net': g('net_name', ''), 'guarded': g('guarded_net_name', ''), 'guard': g('mode') == '1', 'layout': int(g('layout')), 'pitch': nm(g('pitch')), 'seed': int(g('seed')),
                    'off': {'x': nm(g('origin_offset_x')), 'y': nm(g('origin_offset_y'))}, 'size': size, 'drill': drill, 'layers': [] if span == ('F.Cu', 'B.Cu') else CU[CU.index(span[0]):CU.index(span[1]) + 1],
                    'outline': [p(q) for q in re.findall(r'\(xy ([-\d.]+) ([-\d.]+)\)', re.search(r'\(outline\s*\(pts(.*?)\)\s*\)\s*\(', t, re.S)[1])]})
    return out


def record(kicad, d, seed, out, screen):
    os.makedirs(d); f = d + '/t.kicad_pcb'; open(f, 'w').write(board(seed))
    # Classes and a rule of their own, so that not all clearances are alike.
    cls = lambda n, c: {'name': n, 'clearance': c, 'track_width': 0.25, 'via_diameter': 0.6, 'via_drill': 0.3}
    json.dump({'board': {'design_settings': {'rules': {'min_clearance': 0.1, 'min_hole_clearance': 0.25, 'min_hole_to_hole': 0.25}}}, 'net_settings': {'meta': {'version': 5}, 'classes': [cls('Default', 0.2), cls('Wide', 0.45)],
               'netclass_patterns': [{'netclass': 'Wide', 'pattern': 'X*'}]}}, open(d + '/t.kicad_pro', 'w'))
    open(d + '/t.kicad_dru', 'w').write('(version 1)\n(rule a (condition "A.Type == \'Via\' && B.Type == \'Pad\'") (constraint clearance (min 0.3mm)))\n')
    env = dict(os.environ, HOME=d + '/home', KICAD_CONFIG_HOME=d + '/cli'); os.makedirs(d + '/home')
    subprocess.run([kicad + '/bin/kicad-cli', 'pcb', 'drc', '--refill-zones', '--save-board', '-o', d + '/drc.rpt', f], check=True, env=env, stdout=subprocess.DEVNULL)
    shutil.copy(f, out.replace('.kicad_pcb', '.before.kicad_pcb'))
    L.config(d, {})
    for v in ('10.99', '11.0'): open('%s/config/%s/user.hotkeys' % (d, v), 'w').write('pcbnew.Generator.regenerateAll\tF9\n')
    before = os.stat(f).st_mtime_ns; s = L.Screen(screen); p = L.start(kicad, d, f, s)
    try:
        for _ in range(200):
            time.sleep(0.25); w = [x for x in s.windows() if x[4] > 600]
            if w: break
        time.sleep(1); L.settled(p, 20); s.place(w[-1][0], 0, 0, L.W, L.H); s.focus(w[-1][0]); time.sleep(1); s.move(900, 700); s.key('home', wait=1)
        s.key('f9', wait=1); L.settled(p, 60); time.sleep(1); L.settled(p, 60); s.png(d + '/end.png'); s.key('ctrl', 's', wait=1)
        for _ in range(240):
            if os.stat(f).st_mtime_ns != before: break
            time.sleep(0.25)
        else: raise SystemExit('not saved, see %s/end.png and kicad.log' % d)
        time.sleep(1)
    finally: L.stop(p); s.close()
    for x in ('pcb', 'pro', 'dru'): shutil.copy('%s/t.kicad_%s' % (d, x), out[:-3] + x)
    v = areas(open(out).read()); print(out, len(v), 'areas,', sum(map(len, v.values())), 'vias')


def compare(probe, files):
    bad = 0
    for f in files:
        theirs = areas(open(f).read()); same = 0
        old = f.replace('.kicad_pcb', '.before.kicad_pcb')
        with tempfile.NamedTemporaryFile('w', suffix='.json') as t:
            json.dump(asks(open(old).read()), t); t.flush()
            r = subprocess.run([probe, old, f[:-3] + 'pro', f[:-3] + 'dru', t.name], capture_output=True, text=True)
        if r.returncode: raise SystemExit('%s exit %d %s' % (f, r.returncode, r.stderr[-500:]))
        ours = {k: sorted(map(tuple, v)) for k, v in json.loads(r.stdout).items()}; lines = []
        for k, v in theirs.items():
            m = ours.get(k, [])
            if m == v: same += 1; continue
            a, b = sorted(set(v) - set(m)), sorted(set(m) - set(v)); near = sum(min((math.dist(p, q) for q in b), default=9e9) < 100 for p in a)
            lines.append('   %s kicad %d ours %d: only kicad %d, only ours %d, %d of them within 100 nm; %s %s' % (k, len(v), len(m), len(a), len(b), near, a[:3], b[:3]))
        bad += len(lines); print(f, same, 'of', len(theirs), 'areas the same,', sum(map(len, theirs.values())), 'vias'); print('\n'.join(lines[:int(os.environ.get('MAX', 6))]))
    sys.exit(bad > 0)


if __name__ == '__main__':
    what, *a = sys.argv[1:] or ['']
    if what == 'record' and len(a) > 3: record(os.path.abspath(a[0]), os.path.abspath(a[1]), int(a[2]), os.path.abspath(a[3]), int(a[4]) if len(a) > 4 else 77)
    elif what == 'compare' and len(a) > 1: compare(a[0], a[1:])
    else: raise SystemExit(__doc__)
