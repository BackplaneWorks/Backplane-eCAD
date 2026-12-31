"""KiCad's length tuning patterns after its editor's Rebuild All Generators, against ours.

live_tune.py record KICAD DIR SEED OUT.kicad_pcb [SCREEN]   one board of 40 patterns, rebuilt and saved by the editor
live_tune.py again KICAD DIR IN.kicad_pcb OUT.kicad_pcb [SCREEN]   the same for a board there is, its patterns' settings changed
live_tune.py moved KICAD DIR IN.kicad_pcb OUT.kicad_pcb [SCREEN]   `again`, with the ends of the patterns moved too
live_tune.py compare PROBE OUT.kicad_pcb...                 the tracks and the results of each pattern with ours

SEED below 100 tunes single tracks, from 100 on pairs, from 200 on the skew of pairs; those that end in 50 to 99 by delay. PROBE is router_probe.tune.main.
Lines run at all angles and around arcs, through vias and to pads, with tracks, vias and pads of other nets in the way.
KICAD and what `record` needs are as for live_drag.py.
"""
import json, math, os, random, re, shutil, subprocess, sys, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import live_drag as L

W, H, COLS, ROWS = 44, 26, 5, 8
MODES = ['single', 'diff_pair', 'diff_pair_skew']


def beside(pts, d):
    """the line at distance d to the left of pts, with mitred corners"""
    out = []
    for i, p in enumerate(pts):
        n = []
        for a, b in ((i - 1, i), (i, i + 1)):
            if a >= 0 and b < len(pts):
                x, y = pts[b][0] - pts[a][0], pts[b][1] - pts[a][1]; l = math.hypot(x, y); n.append((-y / l, x / l))
        if len(n) == 1: out.append((p[0] + n[0][0] * d, p[1] + n[0][1] * d)); continue
        x, y = n[0][0] + n[1][0], n[0][1] + n[1][1]; k = 2 * d / (x * x + y * y); out.append((p[0] + x * k, p[1] + y * k))
    return out


def board(seed):
    r = random.Random(seed); n = 0; rules = []
    def uid():
        nonlocal n; n += 1; return '%08x-0000-4000-8000-%012x' % (seed + 1, n)
    names = [''] + ['%s%d%s' % (k, i, s) for i in range(COLS * ROWS) for k, s in (('S', '_P'), ('S', '_N'), ('X', ''))]; code = {s: i for i, s in enumerate(names)}
    o = ['(kicad_pcb (version 20250216) (generator "pcbnew") (generator_version "9.99") (general (thickness 1.6)) (paper "A0")',
         '(layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal) (1 "F.Mask" user) (3 "B.Mask" user) (5 "F.SilkS" user) (25 "Edge.Cuts" user)) (setup)']
    o += ['(net %d "%s")' % (i, s) for i, s in enumerate(names)]
    mode = MODES[seed // 100]; timed = seed % 100 >= 50; ps = lambda mm: mm * 6.2
    for i in range(COLS * ROWS):
        x0, y0 = i % COLS * W + 2, i // COLS * H + 2
        P, N = 'S%d_P' % i, 'S%d_N' % i
        w = r.choice([.15, .2, .25]); gap = r.choice([.15, .2, .25]); grid = r.random() < (.7 if mode == 'single' else .9)
        while True:
            a = r.choice([0, 0, 45, -45]) if grid else r.uniform(-30, 30); pts = [(x0 + 3, y0 + 11 + r.uniform(-3, 3))]
            for _ in range(r.randint(1, 4)):
                d = r.uniform(5, 14); pts.append((pts[-1][0] + d * math.cos(math.radians(a)), pts[-1][1] + d * math.sin(math.radians(a))))
                a += r.choice([45, -45]) if grid else r.uniform(-50, 50)
                if abs(a) > 90: a = 0
            if all(x0 + 2 < p[0] < x0 + 38 and y0 + 4 < p[1] < y0 + 18 for p in pts): break
        layer = r.choice(['F.Cu', 'F.Cu', 'B.Cu', 'In1.Cu'])
        lines = [(P, pts)]
        if mode != 'single': lines.append((N, beside(pts, w + gap)))
        bend = r.random() < .3; bases = []; members = []; cut = r.random() < .6; k0 = r.uniform(.05, .3); k1 = r.uniform(.7, .95)
        locked = r.random() < .15
        for name, line in lines:
            line = [(round(x, 6), round(y, 6)) for x, y in line]; pieces = []
            # Corners cut off by arcs, those of a pair about the same centre.
            q = line[0]
            for j in range(1, len(line)):
                e = line[j]
                if bend and j + 1 < len(line):
                    u = [line[j - 1][0] - e[0], line[j - 1][1] - e[1]]; v = [line[j + 1][0] - e[0], line[j + 1][1] - e[1]]; lu, lv = math.hypot(*u), math.hypot(*v)
                    u, v = [c / lu for c in u], [c / lv for c in v]; half = math.acos(max(-1, min(1, u[0] * v[0] + u[1] * v[1]))) / 2
                    side = u[0] * v[1] - u[1] * v[0]; rad = 1.5 + (0 if name == P else (w + gap) * (1 if side > 0 else -1)); t = rad / math.tan(half)
                    m = [u[0] + v[0], u[1] + v[1]]; lm = math.hypot(*m); far = rad / math.sin(half)
                    s, z = (e[0] + u[0] * t, e[1] + u[1] * t), (e[0] + v[0] * t, e[1] + v[1] * t); c = (e[0] + m[0] / lm * far, e[1] + m[1] / lm * far)
                    mid = (c[0] - m[0] / lm * rad, c[1] - m[1] / lm * rad)
                    s, mid, z = [(round(a, 6), round(b, 6)) for a, b in (s, mid, z)]
                    pieces += [(q, s), (s, mid, z)]; q = z
                else: pieces.append((q, e)); q = e
            first, last = pieces[0], pieces[-1]; at = lambda p, k: tuple(round(p[0][c] + (p[-1][c] - p[0][c]) * k, 6) for c in (0, 1))
            if len(pieces) == 1: b0, b1 = at(first, k0), at(first, k1)
            else: b0, b1 = at(first, k0), at(last, k1)
            if len(pieces) == 1: base = [(b0, b1)]; around = [(first[0], b0), (b1, first[1])]
            else: base = [(b0, first[1])] + pieces[1:-1] + [(last[0], b1)]; around = [(first[0], b0), (b1, last[1])]
            text = '(xy %.6f %.6f)' % base[0][0]
            for p in base: text += '(xy %.6f %.6f)' % p[1] if len(p) == 2 else '(arc (start %.6f %.6f) (mid %.6f %.6f) (end %.6f %.6f))' % (*p[0], *p[1], *p[2])
            bases.append((b0, b1, text)); net = '(net %d)' % code[name]
            for own, group in ((True, base), (False, around)):
                for p in group:
                    u = uid(); own and members.append(u)
                    if len(p) == 2: o.append('(segment (start %.6f %.6f) (end %.6f %.6f) (width %g) (layer "%s") %s (uuid "%s"))' % (*p[0], *p[1], w, layer, net, u))
                    else: o.append('(arc (start %.6f %.6f) (mid %.6f %.6f) (end %.6f %.6f) (width %g) (layer "%s") %s (uuid "%s"))' % (*p[0], *p[1], *p[2], w, layer, net, u))
            # What the line goes on to.
            for tip, back in ((first[0], -1), (last[-1], 1)):
                what = r.choice(['pad', 'pad', 'via', 'none', 'far']); dy = -1 if name == P else 1
                if what == 'via':
                    o.append('(via (at %.6f %.6f) (size %g) (drill %g) (layers "F.Cu" "B.Cu") %s (uuid "%s"))' % (*tip, *((.5, .25) if mode == 'single' else (.3, .15)), net, uid())); d = r.uniform(.5, 3)
                    if r.random() < .8: o.append('(segment (start %.6f %.6f) (end %.6f %.6f) (width %g) (layer "%s") %s (uuid "%s"))' % (tip[0], tip[1], tip[0], tip[1] + dy * d, w, 'B.Cu' if layer != 'B.Cu' else 'F.Cu', net, uid()))
                if what == 'far':
                    d = r.uniform(.5, 3); o.append('(segment (start %.6f %.6f) (end %.6f %.6f) (width %g) (layer "%s") %s (uuid "%s"))' % (*tip, tip[0], tip[1] + dy * d, r.choice([w, .3]), layer, net, uid()))
                if what == 'pad':
                    die = r.choice(['', '', ' (die_length %g)' % round(r.uniform(.1, 2), 3)]); kind = r.choice(['smd', 'thru_hole']) if layer != 'In1.Cu' else 'thru_hole'
                    shape = '(size %g %g)' % (((.6, .6) if kind == 'thru_hole' else (.5, r.choice([.3, .6]))) if mode == 'single' else (.3, .3)); lay = '"%s"' % layer if kind == 'smd' else '"*.Cu"'
                    off = (0, 0) if r.random() < .8 else (.1, 0)
                    o.append('(footprint "a:b" (layer "F.Cu") (uuid "%s") (at %.6f %.6f) (property "Reference" "U%d" (at 0 0) (layer "F.SilkS") (uuid "%s") (effects (font (size 1 1) (thickness 0.15)))) (property "Value" "V" (at 0 1) (layer "F.SilkS") (uuid "%s") (effects (font (size 1 1) (thickness 0.15)))) (pad "1" %s %s (at 0 0) %s%s (layers %s) (net %d "%s")%s (uuid "%s")))' % (
                        uid(), tip[0] + off[0], tip[1] + off[1], n, uid(), uid(), kind, r.choice(['circle', 'rect', 'oval']) if kind == 'smd' else 'circle', shape, ' (drill %g)' % (.3 if mode == 'single' else .15) if kind == 'thru_hole' else '', lay, code[name], name, die, uid()))
        long = sum(math.dist(a, b) for a, b in zip(pts, pts[1:]))
        # Others in the way.
        for _ in range(r.randint(0, 6)):
            j = r.randrange(len(pts) - 1); k = r.random(); far = r.uniform(.8, 2.5) * r.choice([1, -1]); a, b = pts[j], pts[j + 1]; l = math.dist(a, b); q = (-(b[1] - a[1]) / l, (b[0] - a[0]) / l)
            if far > 0 and mode != 'single': far += w + gap
            c = (a[0] + (b[0] - a[0]) * k + q[0] * far, a[1] + (b[1] - a[1]) * k + q[1] * far)
            if min(math.dist(c, (a[0] + (b[0] - a[0]) * t / 40, a[1] + (b[1] - a[1]) * t / 40)) for a, b in zip(pts, pts[1:]) for t in range(41)) < .7 + (w + gap if mode != 'single' else 0): continue
            if r.random() < .5: o.append('(via (at %.6f %.6f) (size 0.5) (drill 0.25) (layers "F.Cu" "B.Cu") (free yes) (net %d) (uuid "%s"))' % (*c, code['X%d' % i], uid()))
            else:
                t = r.uniform(.2, 2) * (1 if far > 0 else -1); o.append('(segment (start %.6f %.6f) (end %.6f %.6f) (width 0.2) (layer "%s") (net %d) (uuid "%s"))' % (*c, c[0] + q[0] * t, c[1] + q[1] * t, layer, code['X%d' % i], uid()))
        most = r.choice([1, 1, 2, .5]); least = r.choice([.2, .2, .1, .5]); least = min(least, most)
        want = r.choice([1e6, 1e6, long * r.uniform(1.05, 1.6), long * r.uniform(1.05, 1.6), long * .8]); skew = r.choice([0, 0, round(r.uniform(.2, 5), 3), -1]); free = r.random() < .5
        if not free:
            t = 'S%d_*' % i
            if timed: rules.append('(rule l%d (condition "A.NetName == \'%s\'") (constraint %s (min %.5gps) (opt %.5gps) (max %.5gps)))' % ((i, t, 'length', *((ps(want) - 3, ps(want), ps(want) + 3) if want < 1e6 else (ps(long * 1.2), ps(long * 1.3), ps(long * 1.4)))) if mode != 'diff_pair_skew' else (i, t, 'skew', ps(skew) - 1, ps(skew), ps(skew) + 1)))
            elif True:
                pass
            if timed: pass
            elif mode != 'diff_pair_skew': rules.append('(rule l%d (condition "A.NetName == \'%s\'") (constraint length %s))' % (i, t, '(min %.4gmm) (max %.4gmm)' % (want, want + 1) if want < 1e6 and r.random() < .5 else '(min %.6gmm) (opt %.6gmm) (max %.6gmm)' % ((want - .5, want, want + .5) if want < 1e6 else (long * 1.2, long * 1.3, long * 1.4))))
            else: rules.append('(rule l%d (condition "A.NetName == \'%s\'") (constraint skew (min %.4gmm) (opt %.4gmm) (max %.4gmm)))' % (i, t, skew - .2, skew, skew + .2))
        f = lambda v: '%.6f' % v; yes = lambda b: 'yes' if b else 'no'
        o.append('(generated (uuid "%s") (type tuning_pattern) (name "Tuning Pattern") (layer "%s")%s (base_line (pts %s))%s (corner_radius_percent %d) (end (xy %.6f %.6f)) (initial_side "%s") (is_time_domain %s) (last_diff_pair_gap %g) (last_netname "%s") (last_status "tuned") (last_track_width %s) (last_tuning_length 0) (max_amplitude %g) (min_amplitude %g) (min_spacing %g) (origin (xy %.6f %.6f)) (override_custom_rules %s) (rounded %s) (single_sided %s) (target_delay %s) (target_delay_max %s) (target_delay_min %s) (target_length %s) (target_length_max %s) (target_length_min %s) (target_skew %s) (target_skew_max %s) (target_skew_min %s) (tuning_mode "%s") (members %s))' % (
            uid(), layer, '', bases[0][2], ' (base_line_coupled (pts %s))' % bases[1][2] if mode == 'diff_pair' else '', r.choice([80, 80, 100, 50, 0]), *bases[0][1], r.choice(['left', 'right', 'default']), yes(timed), gap, P, f(r.choice([w, w, w, 0])), most, least, r.choice([.6, .6, .4, 1, 1.5]), *bases[0][0],
            yes(free), yes(r.random() < .7), yes(r.random() < .2), *((f(ps(want)), f(ps(want) + 1), f(ps(want) - 1)) if timed and want < 1e6 else ('1000000', '1000000', '0')), f(want), f(want + .1 if want < 1e6 else want), f(want - .1 if want < 1e6 else 0), f(skew), f(skew + .1), f(skew - .1), mode, ' '.join('"%s"' % m for m in (members if mode != 'diff_pair_skew' else members[:len(base)]))))
    return '\n'.join(o) + ')\n', '(version 1)\n' + '\n'.join(rules) + '\n'


def tracks(text):
    out = {}
    for m in re.finditer(r'\((segment|arc)\s+(\(start[^()]*\)\s*(?:\(mid[^()]*\)\s*)?\(end[^()]*\)\s*\(width.*?)\(uuid "([^"]*)"\)', text, re.S):
        g = lambda k: tuple(round(float(v) * 1e6) for v in re.search(r'\(%s ([-\d.]+) ([-\d.]+)\)' % k, m[2]).groups())
        net = (re.search(r'\(net "?([^")]*)"?\)', m[2]) or [0, ''])[1]
        out[m[3]] = (net, re.search(r'\(layer "([^"]*)"', m[2])[1], round(float(re.search(r'\(width ([\d.]+)', m[2])[1]) * 1e6), *sorted((g('start'), g('end'))), g('mid') if m[1] == 'arc' else None)
    return out


def patterns(text):
    out = {}
    for t in re.split(r'\(generated\s', text)[1:]:
        if 'tuning_pattern' not in t[:200]: continue
        g = lambda k: (re.search(r'\(%s "?([^")]*)"?\)' % k, t) or [0, ''])[1]
        out[re.search(r'\(uuid "([^"]*)"', t)[1]] = {'members': re.findall(r'"([^"]+)"', re.search(r'\(members([^)]*)\)', t)[1]), **{k: g(k) for k in ('last_status', 'last_tuning_length', 'initial_side', 'target_length', 'target_length_min', 'target_length_max', 'target_skew', 'last_track_width', 'last_diff_pair_gap', 'last_netname', 'corner_radius_percent', 'rounded', 'tuning_mode')},
            'base': re.findall(r'([-\d.]+) ([-\d.]+)\)', re.search(r'\(base_line\s*\(pts(.*?)\)\s*\)\s*\(', t, re.S)[1])}
    return out


def run(kicad, d, out, screen):
    f = d + '/t.kicad_pcb'; os.makedirs(d + '/home'); L.config(d, {})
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
    v = patterns(open(out).read()); print(out, len(v), 'patterns,', sum(len(q['members']) for q in v.values()), 'tracks')


def record(kicad, d, seed, out, screen):
    os.makedirs(d); f = d + '/t.kicad_pcb'; text, rules = board(seed); open(f, 'w').write(text); open(d + '/t.kicad_dru', 'w').write(rules)
    cls = lambda n, c: {'name': n, 'clearance': c, 'track_width': 0.25, 'via_diameter': 0.6, 'via_drill': 0.3, 'diff_pair_gap': 0.2, 'diff_pair_width': 0.2}
    delays = {'F.Cu': 5800000, 'In1.Cu': 7100000, 'B.Cu': 6300000}
    if seed % 10 == 3: del delays['B.Cu']
    if seed % 100 >= 50: rate = {'tuning_profile': 'T'}; profiles = [{'profile_name': 'T', 'type': int(seed >= 100), 'target_impedance': 50.0, 'frequency': 1e9, 'model_solder_mask': False, 'enable_time_domain_tuning': True, 'via_prop_delay': 6700000, 'net_chain_bridge_prop_delay': 0,
        'layer_entries': [{'signal_layer': a, 'top_reference_layer': 'UNDEFINED', 'bottom_reference_layer': 'UNDEFINED', 'width': 200000, 'diff_pair_gap': 200000, 'delay': v} for a, v in delays.items()],
        'via_overrides': [{'signal_layer_from': 'F.Cu', 'signal_layer_to': 'B.Cu', 'via_layer_from': 'F.Cu', 'via_layer_to': 'B.Cu', 'delay': 12500000}] if seed % 2 else []}]
    else: rate = {}; profiles = []
    json.dump({'board': {'design_settings': {'rules': {'min_clearance': 0.1, 'min_hole_clearance': 0.25, 'min_hole_to_hole': 0.25, 'min_track_width': 0.1, 'use_height_for_length_calcs': seed % 2 == 0}}}, 'net_settings': {'meta': {'version': 5}, 'classes': [cls('Default', 0.15) | rate, cls('Wide', 0.3)],
               'netclass_patterns': [{'netclass': 'Wide', 'pattern': 'X*'}]}, 'tuning_profiles': {'meta': {'version': 2}, 'tuning_profiles_impedance_geometric': profiles}}, open(d + '/t.kicad_pro', 'w'))
    env = dict(os.environ, HOME=d + '/cli', KICAD_CONFIG_HOME=d + '/cli'); os.makedirs(d + '/cli')
    subprocess.run([kicad + '/bin/kicad-cli', 'pcb', 'upgrade', '--force', f], check=True, env=env, stdout=subprocess.DEVNULL)
    shutil.copy(f, out.replace('.kicad_pcb', '.before.kicad_pcb')); run(kicad, d, out, screen)


def again(kicad, d, src, out, screen):
    """other settings on a board that has its meanders already"""
    os.makedirs(d); f = d + '/t.kicad_pcb'; r = random.Random(src); text = open(src).read()
    for x in ('pro', 'dru'): shutil.copy(src.replace('.before', '')[:-3] + x, d + '/t.kicad_' + x)
    parts = re.split(r'(?=\(generated\s)', text)
    for i in range(1, len(parts)):
        parts[i] = re.sub(r'\(max_amplitude [\d.]+\)', '(max_amplitude %g)' % r.choice([.6, .8, 1.2]), parts[i], count=1)
        parts[i] = re.sub(r'\(corner_radius_percent [\d.]+\)', '(corner_radius_percent %d)' % r.choice([80, 60, 100]), parts[i], count=1)
        if MOVED:
            # an end dragged along the line, or off it, as a person does with the handles
            o, e = (tuple(float(v) for v in re.search(r'\(%s\s+\(xy ([-\d.]+) ([-\d.]+)\)' % k, parts[i]).groups()) for k in ('origin', 'end'))
            for k, (p, q) in (('origin', (o, e)), ('end', (e, o))):
                # its editor moves the start onto the meanders there are before it takes the new place, which no person sees
                if r.random() < .3 or k == 'origin' and len(re.findall(r'"', parts[i].split('(members')[1].split(')')[0])) > 12: continue
                c = r.uniform(-.15, .4); up = r.choice([0, 0, .3, -.3]); v = (round(p[0] + (q[0] - p[0]) * c, 6), round(p[1] + (q[1] - p[1]) * c + up, 6))
                parts[i] = re.sub(r'\(%s\s+\(xy [-\d.]+ [-\d.]+\)' % k, '(%s (xy %.6f %.6f)' % (k, *v), parts[i], count=1)
    open(f, 'w').write(''.join(parts)); shutil.copy(f, out.replace('.kicad_pcb', '.before.kicad_pcb')); run(kicad, d, out, screen)


def compare(probe, files):
    bad = 0; most = int(os.environ.get('MAX', 6))
    for f in files:
        old = f.replace('.kicad_pcb', '.before.kicad_pcb'); before, after = tracks(open(old).read()), tracks(open(f).read()); want, was = patterns(open(f).read()), patterns(open(old).read())
        r = subprocess.run([probe, old, f[:-3] + 'pro', f[:-3] + 'dru'], capture_output=True, text=True)
        if r.returncode: raise SystemExit('%s exit %d %s' % (f, r.returncode, r.stderr[-1500:]))
        same = near = 0; lines = []
        for t in json.loads(r.stdout):
            c, k = t['change'], t['uuid']; q = patterns(c['pattern'] or '').get(k) if c['pattern'] else None; w = want.get(k)
            if not w: lines.append('   %s is gone in kicad, ours: %s' % (k[-6:], c['why'] or 'kept')); continue
            nets = {w['last_netname'], w['last_netname'][:-1] + ('N' if w['last_netname'].endswith('P') else 'P')}
            ours = {u: v for u, v in before.items() if u not in c['gone']}; ours.update(tracks('\n'.join(c['put'])))
            a = {v for v in after.values() if v[0] in nets}; b = {v for v in ours.values() if v[0] in nets}
            far = lambda s, o: [v for v in s - o if not any(v[:3] == x[:3] and all(math.dist(p, q) <= 3 for p, q in zip(v[3:5], x[3:5])) and (v[5] is None) == (x[5] is None) for x in o)]
            props = [(p, w[p], q[p]) for p in w if q and p not in ('members', 'base') and not (p == 'last_diff_pair_gap' and w['tuning_mode'] != 'diff_pair') and w[p] != q[p] and not (re.match(r'-?[\d.]+(e-\d+)?$', w[p]) and abs(float(w[p]) - float(q[p])) < max(5e-6 if p == 'last_tuning_length' else 1e-9, abs(float(w[p])) * 1e-9))]
            if q and len(w['members']) != len(q['members']): props.append(('members', len(w['members']), len(q['members'])))
            if a == b and not props and not c['why']: same += 1; continue
            x, y = far(a, b), far(b, a)
            if not x and not y and not props and not c['why']: near += 1; continue
            lines.append('   %s %s %s kicad %d ours %d: only kicad %d, only ours %d %s; %s; %s %s' % (k[-6:], w['last_netname'], w['last_status'], len(a), len(b), len(x), len(y), c['why'][:60], props, sorted(x, key=str)[:2], sorted(y, key=str)[:2]))
        bad += len(lines); print(f, same, 'the same,', near, 'within 3 nm, of', len(want), 'patterns'); print('\n'.join(lines[:most]))
    sys.exit(bad > 0)


if __name__ == '__main__':
    what, *a = sys.argv[1:] or ['']
    MOVED = what == 'moved'
    if what == 'record' and len(a) > 3: record(os.path.abspath(a[0]), os.path.abspath(a[1]), int(a[2]), os.path.abspath(a[3]), int(a[4]) if len(a) > 4 else 77)
    elif what in ('again', 'moved') and len(a) > 3: again(*map(os.path.abspath, a[:4]), int(a[4]) if len(a) > 4 else 77)
    elif what == 'compare' and len(a) > 1: compare(a[0], a[1:])
    else: raise SystemExit(__doc__)
