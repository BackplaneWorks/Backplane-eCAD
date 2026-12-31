"""KiCad's own Spread Tracks, driven by mouse and keys as in live_drag.py, against ours.

live_spread.py record KICAD DIR SEED OUT.json [DISTANCE] [SCREEN]   70 boards of one root and one to four tracks beside it
live_spread.py compare PROBE OUT.json...                             the same with ours, all copper of each

DISTANCE is the setting of the tool in nm (300000). SEED below 100 has nothing else on the board, from 100 on vias and tracks in the way, from 200 on
rounded corners in the lines that are spread. The mouse goes to its last place at once: where a track finds no way there KiCad takes the one it had
found for the place before, and mixes both. KICAD, PROBE and what `record` needs are as for live_drag.py.
"""
import json, math, os, random, subprocess, sys, tempfile
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import live_drag as L


def cases(seed, n=70):
    r = random.Random(seed); out = []; nets = ['OTHER', 'THIRD', 'FOURTH', 'OTHER']; tries = 0
    while len(out) < n and tries < 40:
        tries += 1
        for c in L.make(seed * 41 + 31000 + tries, 400):
            if len(out) == n: break
            p = c['pts']; k = len(p) - 1
            dirs = [[(b[j] - a[j]) / math.dist(a, b) for j in (0, 1)] for a, b in zip(p, p[1:])]
            if any(dirs[j][0] * dirs[j + 1][0] + dirs[j][1] * dirs[j + 1][1] < 0.5 for j in range(k - 1)): continue
            pitch = r.choice([0.3, 0.45, 0.5, 0.6]); sides = r.choice([(1,), (-1,), (1, -1)]); lanes = []
            for l in range(r.randint(1, 3)):
                side = sides[l % len(sides)]; off = side * (l // len(sides) + 1) * pitch; q = []
                for j in range(k + 1):
                    u, v = dirs[max(j - 1, 0)], dirs[min(j, k - 1)]; nx, ny = -u[1] - v[1], u[0] + v[0]; h = math.hypot(nx, ny); cos = h / 2
                    q.append([round(p[j][0] + nx / h * off / cos, 6), round(p[j][1] + ny / h * off / cos, 6)])
                lanes.append(q)
            flat = [v for q in lanes for v in q]
            if not all(0.8 <= v[0] <= 11.2 and 0.8 <= v[1] <= 9.2 for v in flat) or any(math.dist(a, b) < 0.9 for q in lanes for a, b in zip(q, q[1:])): continue
            # Where the mouse takes the root and leaves it: places of the grid that lie on it.
            on = []
            for a, b in zip(p, p[1:]):
                m = round(max(abs(b[0] - a[0]), abs(b[1] - a[1])) * 2)
                on += [[a[0] + (b[0] - a[0]) * t / m, a[1] + (b[1] - a[1]) * t / m] for t in range(m + 1)]
            on = [v for v in on if all(abs(2 * w - round(2 * w)) < 1e-9 for w in v)]
            pairs = [(a, b) for a in on for b in on if math.dist(a, b) >= 1]
            if not pairs: continue
            a, b = r.choice(pairs); extra = []; also = []; pick = []; mid = {}
            for l, q in enumerate(lanes):
                chosen = set(r.sample(range(k), r.choice([1, 1, min(2, k)])))
                for j, (x, y) in enumerate(zip(q, q[1:])):
                    if j in chosen: also.append(len(extra)); pick.append([(x[t] + y[t]) / 2 for t in (0, 1)])
                    if seed >= 200 and j + 1 < k and math.dist(x, y) > 1 and math.dist(y, q[j + 2]) > 1:
                        # A rounded corner at y, of the radius that takes 0.4 mm off both.
                        d, e = [(y[t] - x[t]) / math.dist(x, y) for t in (0, 1)], [(q[j + 2][t] - y[t]) / math.dist(y, q[j + 2]) for t in (0, 1)]
                        s, z = [round(y[t] - 0.4 * d[t], 6) for t in (0, 1)], [round(y[t] + 0.4 * e[t], 6) for t in (0, 1)]
                        half = math.acos(max(-1, min(1, d[0] * e[0] + d[1] * e[1]))) / 2
                        if half > 0.1:
                            R = 0.4 / math.tan(half); w = [e[t] - d[t] for t in (0, 1)]; h = math.hypot(*w); f = R / math.cos(half) - R
                            m = [round(y[t] + w[t] / h * f, 6) for t in (0, 1)]
                            extra.append('(segment (start %%%.6f,%.6f%%) (end %%%.6f,%.6f%%) (width 0.25) (layer "F.Cu") (net %s) (uuid "UUID"))' % (*x, *s, nets[l]))
                            mid[l] = '(arc (start %%%.6f,%.6f%%) (mid %%%.6f,%.6f%%) (end %%%.6f,%.6f%%) (width 0.25) (layer "F.Cu") (net %s) (uuid "UUID"))' % (*s, *m, *z, nets[l]); extra.append(mid[l])
                            q[j + 1] = z; continue
                    extra.append('(segment (start %%%.6f,%.6f%%) (end %%%.6f,%.6f%%) (width 0.25) (layer "F.Cu") (net %s) (uuid "UUID"))' % (*x, *y, nets[l]))
            if seed >= 200 and not mid: continue
            if 100 <= seed < 200:
                segs = [z for q in [p] + lanes for z in zip(q, q[1:])]; put = 0
                for _ in range(80):
                    if put == r.choice([1, 2, 3]): break
                    v = (round(a[0] + r.uniform(-2.5, 2.5), 3), round(a[1] + r.uniform(-2.5, 2.5), 3)); w = (round(v[0] + r.choice([0, 0.8]), 3), v[1])
                    if not all(1 <= t[0] <= 11 and 1 <= t[1] <= 9 for t in (v, w)) or min(L.gap(v, w, *x) for x in segs) < 0.65: continue
                    put += 1
                    extra.append('(via (at %%%.3f,%.3f%%) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net 0) (uuid "UUID"))' % v if v == w else
                                 '(segment (start %%%.3f,%.3f%%) (end %%%.3f,%.3f%%) (width 0.25) (layer "F.Cu") (net 0) (uuid "UUID"))' % (*v, *w))
                if not put: continue
            seg = min(range(k), key=lambda j: L.gap(a, a, p[j], p[j + 1]))
            out.append({'pts': p, 'seg': seg, 'grab': a, 'to': b, 'way': [b, b], 'extra': extra, 'also': also, 'pick': pick, 'spread': True})
    return out


def lines(segs):
    """the copper of a net as few straight tracks as it can be: KiCad leaves tracks cut in two where a part of them could move"""
    v = [(tuple(a), tuple(b), tuple(m), w) for a, b, m, w in segs if a != b]
    again = True
    while again:
        again = False; at = {}
        for x in v:
            for p in x[:2]: at.setdefault(p, []).append(x)
        for p, two in at.items():
            if len(two) != 2 or two[0] == two[1] or two[0][2] or two[1][2] or two[0][3] != two[1][3]: continue
            a, b = (x[1] if x[0] == p else x[0] for x in two); d = math.dist(a, b)
            if not d or abs((b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])) / d > 2 or (p[0] - a[0]) * (b[0] - p[0]) + (p[1] - a[1]) * (b[1] - p[1]) < 0: continue
            v = [x for x in v if x not in two] + [(*sorted([a, b]), (), two[0][3])]; again = True; break
    return sorted((*sorted(x[:2]), x[2], x[3]) for x in v)


def torn(before, after):
    """whether a net's tracks no longer join the ends that they joined"""
    for k, v in before.items():
        at, ends = {}, {}
        find = lambda p: p if at.setdefault(p, p) == p else find(at[p])
        for x in after.get(k, []): at[find(x[0])] = find(x[1])
        for x in v:
            for p in x[:2]: ends[p] = ends.get(p, 0) + 1
        tips = [p for p, n in ends.items() if n == 1]
        if len({find(p) for p in tips}) > 1: return True
    return False


def compare(probe, files):
    for f in files:
        d = json.load(open(f)); cs = d['cases']; text = L.board(cs); n = len(cs); cell = lambda p: int(p[0] // (L.CW * 1e6)) + L.COLS * int(p[1] // (L.CH * 1e6))
        nm = lambda i, p: [round(1e6 * v) for v in L.place(i, p)]
        def cells(t):
            o = [{} for _ in range(n)]
            for k, v in t.items():
                for a, b, m, w, *_ in v:
                    if cell(a) < n: o[cell(a)].setdefault(k, []).append((tuple(a), tuple(b), tuple(m), w))
            return [{k: lines(v) for k, v in c.items()} for c in o]
        name = lambda k: '' if k in ('', '-', '0') else k if not k.isdigit() else 'n%d' % (int(k) - 1) if int(k) <= n else 'b%d' % (int(k) - n - 1)
        was = {name(k): v for k, v in L.tracks(text, True).items()}; theirs = cells({name(k): v for k, v in d['tracks'].items()})
        with tempfile.TemporaryDirectory() as t:
            open(t + '/b.kicad_pcb', 'w').write(text)
            json.dump([{'seed': L.uid(i, c['seg']), 'x': 0, 'y': 0, 'spread': d['spread'], 'also': [L.uid(i, 100 + k) for k in c['also']], 'mouse': [nm(i, c['grab']), nm(i, c['to'])]} for i, c in enumerate(cs)], open(t + '/m.json', 'w'))
            r = subprocess.run([probe, t + '/b.kicad_pcb', t + '/m.json'], capture_output=True, text=True)
        if r.returncode: print(f, 'exit', r.returncode, r.stderr[-500:]); return
        rows = {}
        for l in r.stdout.splitlines(): k, *w = l.split(); rows.setdefault(int(k), []).append(w)
        same = near = stays = moved = tore = 0; bad = []; before = cells(was)
        for i in range(n):
            mine = {k: list(v) for k, v in was.items()}
            for w in rows.get(i, []):
                if w[0] == '-': mine = {k: [x for x in v if x[4] != w[1]] for k, v in mine.items()}
                if w[0] == '+': q = list(map(int, w[1:6])); mine.setdefault(name(w[6]), []).append(((q[0], q[1]), (q[2], q[3]), (), q[4], ''))
                if w[0] == 'a': q = list(map(int, w[1:8])); mine.setdefault(name(w[8]), []).append(((q[0], q[1]), (q[4], q[5]), (q[2], q[3]), q[6], ''))
            a, b = cells(mine)[i], theirs[i]; moved += b != before[i]
            close = lambda: a.keys() == b.keys() and all(len(a[k]) == len(b[k]) and all(math.dist(p, q) <= 10 for x, y in zip(a[k], b[k]) for p, q in zip(x[:2], y[:2])) for k in a)
            if a == b: same += 1
            elif close(): near += 1
            elif torn(before[i], b) and a == before[i]: tore += 1
            else: stays += b == before[i]; bad.append((i, a, b, 'KiCad left it' if b == before[i] else 'ours left it' if a == before[i] else 'KiCad tore it' if torn(before[i], b) else 'OURS TORE IT' if torn(before[i], a) else rows.get(i, [['?']])[0][0]))
        print(f, same, 'of', n, 'the same,', near, 'within 10 nm,', tore, 'left by ours where KiCad drops tracks,', moved, 'changed by KiCad,', stays, 'of the others left by KiCad')
        for i, a, b, how in bad[:int(os.environ.get('MAX', 6))]:
            ox, oy = L.place(i, (0, 0)); sh = lambda v: ' '.join('(%g,%g)-(%g,%g)' % (p[0] / 1e6 - ox, p[1] / 1e6 - oy, q[0] / 1e6 - ox, q[1] / 1e6 - oy) for p, q, *_ in v)
            print('  ', i, how, cs[i]['pts'], cs[i]['grab'], cs[i]['to'], 'picked', cs[i]['pick'])
            for k in sorted(set(a) | set(b)):
                if a.get(k) != b.get(k): print('     ', k, '\n        was  ', sh(before[i].get(k, [])), '\n        kicad', sh(b.get(k, [])), '\n        ours ', sh(a.get(k, [])))


if __name__ == '__main__':
    what, *a = sys.argv[1:] or ['']
    if what == 'record' and len(a) > 3:
        cs = cases(int(a[2])); far = int(a[4]) if len(a) > 4 else 300000
        text = L.run(os.path.abspath(a[0]), os.path.abspath(a[1]), cs, {'mode': 2, 'spread_tracks_distance': far}, int(a[5]) if len(a) > 5 else 77)
        json.dump({'cases': cs, 'spread': far, 'tracks': L.tracks(text, True)}, open(a[3], 'w'))
    elif what == 'compare' and len(a) > 1: compare(a[0], a[1:])
    else: raise SystemExit(__doc__)
