"""Where a single track starts and ends in KiCad's editor, and on which net, for many clicks on one board.

live_clicks.py KICAD DIR SEED OUT.json [SCREEN] [MODE]

DIR must not exist. The board has a cell for each case: pads, tracks and vias with and without a net, and empty space.
A track is started with X and ended with a click and End, both off the grid of 0.5 mm. OUT.json has [layer, pointer, the grid
point nearest to it, start or null, end pointer, its grid point, end, net] for each, and next to it OUT.kicad_pcb is the board
before. The app's test `tracks_start_and_end_as_in_kicad` reads both.

With MODE half of the copper at the ends is on the back: `via` puts a via at the end with V, `hide` hides the back, and `dim`
dims the layers that are not in use. The test takes the mode from the name of the file: `via.json`, `hide.json` or `dim.json`."""
import sys, os, json, re, time, random, math
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__))); import live_drag as L

N = L.COLS * L.ROWS
PAD = '(footprint "T:P" (layer "F.Cu") (uuid "UUID") (at %{},{}%) (attr smd) (pad "1" smd rect (at 0 0) (size {} {}) (layers "F.Cu") {} (uuid "PADID")))'
TRACK = '(segment (start %{},{}%) (end %{},{}%) (width 0.25) (layer "F.Cu") {} (uuid "UUID"))'
VIA = '(via (at %{},{}%) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") {} (uuid "UUID"))'
MINE, NONE, OTHER = '(net NET "NAME")', '', '(net OTHER "NAME")'


def cases(seed, mode=''):
    r = random.Random(seed); out = []
    for i in range(N):
        # What stands on the left, where the track starts, and on the right, where it ends.
        what = i % 14; near = lambda p, far=0.12: [round(p[0] + r.uniform(-far, far), 3), round(p[1] + r.uniform(-far, far), 3)]  # A pixel is 0.1 mm, and the grid turns over at 0.25.
        a, b = [3.0, r.choice([4.0, 4.5, 5.0])], [9.0, r.choice([4.0, 5.0, 6.5])]
        off = r.choice([0, 0.13, 0.27]); a2 = [a[0] + off, a[1]]; extra = []
        def put(kind, at, net):
            had = len(extra); new(kind, at, net)
            if mode and at is b and r.random() < 0.5 and kind != 'via': extra[had] = extra[had].replace('(layers "F.Cu")', '(layers "B.Cu")') if kind == 'pad' else extra[had].replace('"F.Cu"', '"B.Cu"')
        def new(kind, at, net):
            if kind == 'pad': extra.append(PAD.format(*at, *r.choice([(1.5, 1), (1, 1)]), net))
            elif kind == 'via': extra.append(VIA.format(*at, net))
            else: extra.append(TRACK.format(at[0], at[1] - 1.5, *at, net))
        kind = r.choice(['pad', 'via', 'track'])
        if what in (0, 1): pass                                                 # nowhere to nowhere
        elif what in (2, 3): put(kind, b, MINE)                                 # nowhere to a net
        elif what in (4, 5): put(kind, b, NONE)                                 # nowhere to copper without one
        elif what in (6, 7, 8): put(kind, a2, NONE)                             # from copper without a net
        elif what == 9: put(kind, a2, NONE); put(r.choice(['pad', 'via', 'track']), b, MINE)
        elif what == 10: put(kind, a2, NONE); put(r.choice(['pad', 'via', 'track']), b, NONE)
        elif what == 11: put(kind, a2, MINE)                                    # from a net
        elif what == 12: put(kind, a2, MINE); put(r.choice(['pad', 'via', 'track']), b, MINE)
        else:                                                                   # too near to start
            extra.append(PAD.format(a[0] - 0.95, a[1], 1.5, 1, OTHER)); extra.append(PAD.format(a[0] + 0.89, a[1], 1.5, 1, OTHER))
        # Every cell has a track of its net far from all this, so that the net is there.
        out.append({'pts': [[1, 9], [2, 9]], 'seg': 0, 'extra': extra, 'from': near(a, 0.1 if what == 13 else 0.12), 'to': near(b), 'what': what})
    return out


def main(kicad, d, seed, out, screen=78, mode=''):
    d = os.path.abspath(d); os.makedirs(d); todo = cases(int(seed), mode); f = d + '/t.kicad_pcb'
    n = [0]
    def number(_): n[0] += 1; return L.uid(5000, n[0])
    # Pads say the name of their net, tracks and vias only its number.
    text = re.sub(r'\(net (\d+) "NAME"\)', lambda m: '(net %s "n%d")' % (m[1], int(m[1]) - 1), re.sub('PADID', number, L.board(todo)))
    text = re.sub(r'(\((?:segment|via) .*?)\(net (\d+) "[^"]*"\)', r'\1(net \2)', text); open(f, 'w').write(text); open(out[:-5] + '.kicad_pcb', 'w').write(text); before = os.stat(f).st_mtime_ns
    L.config(d, {'mode': 2}); c = d + '/config/10.99/pcbnew.json'; j = json.load(open(c)); j['editing'].update(magnetic_pads=2, magnetic_tracks=2); json.dump(j, open(c, 'w'))
    # Which layers are seen is in the file beside the project. F.Cu is bit 0 and B.Cu bit 2.
    seen = {'visible_layers': '%08x_%08x_%08x_%08x' % (*[0xffffffff] * 3, 0xffffffff - 4 * (mode == 'hide')), 'high_contrast_mode': int(mode == 'dim')}
    if mode in ('hide', 'dim'): json.dump({'board': seen, 'meta': {'filename': 't.kicad_prl', 'version': 5}}, open(d + '/t.kicad_prl', 'w')); json.dump({'meta': {'filename': 't.kicad_pro', 'version': 3}}, open(d + '/t.kicad_pro', 'w'))
    s = L.Screen(int(screen)); p = L.start(os.path.abspath(kicad), d, f, s); told = []
    try:
        for _ in range(200):
            time.sleep(0.25); w = [x for x in s.windows() if x[4] > 600]
            if w: break
        time.sleep(1); L.settled(p, 20); s.place(w[-1][0], 0, 0, L.W, L.H); s.focus(w[-1][0]); time.sleep(1); s.move(900, 700); s.key('home', wait=1); L.settled(p)
        bar = lambda: min(s.grab()[122][4 * 1000:4 * 1000 + 3]) > 200
        spots = {}
        def view():
            now = bar()
            if now not in spots: s.move(900, 700, wait=0.2); spots[now] = L.find(s)
            return spots[now]
        for go, i in [(0, i) for i in range(3)] + [(1, i) for i in range(N)]:
            s.key('esc'); s.key('esc'); L.settled(p); ox, oy, k = view(); mouse = []
            for step, q in ((0, todo[i]['from']), (1, todo[i]['to'])):
                if step: ox, oy, k = view()  # A refusal puts a message over the canvas.
                q = L.place(i, q); x, y = round(ox + q[0] * k), round(oy + q[1] * k); at = [(x - ox) / k, (y - oy) / k]; mouse.append(at)
                s.move(x - 3, y, wait=0.05); L.settled(p); s.move(x, y, wait=0.08); L.settled(p)
                if step == 0: s.key('x', wait=0.1); L.settled(p)
                elif mode == 'via': s.key('v', wait=0.1); L.settled(p); s.move(x - 1, y, wait=0.05); s.move(x, y, wait=0.08); L.settled(p)
            if go: s.button(1); s.button(0); L.settled(p)  # That ends a track on copper, and a second click would open its properties.
            if go: s.key('end'); L.settled(p); time.sleep(0.05)
            if i == 6: s.png(d + '/six.png')
            if go: told.append(mouse)
        s.move(900, 700); s.key('esc'); s.key('esc'); s.png(d + '/end.png'); s.key('ctrl', 's', wait=1)
        for _ in range(80):
            if os.stat(f).st_mtime_ns != before: break
            time.sleep(0.25)
        else: raise SystemExit('not saved, see %s/end.png' % d)
        time.sleep(0.5)
    finally: L.stop(p); s.close()
    old = set(re.findall(r'\(uuid "([^"]+)"\)', text)); new = {}
    names = L.tracks(open(f).read(), True)
    for net, all in names.items():
        for t in all:
            if t[4] not in old: new.setdefault(int(t[0][1] // (L.CH * 1e6)) * L.COLS + int(t[0][0] // (L.CW * 1e6)), []).append((net, t[0], t[1]))
    holes = {int(y // (L.CH * 1e6)) * L.COLS + int(x // (L.CW * 1e6)): [x / 1e6, y / 1e6] for x, y, _, id in L.vias(open(f).read()) if id not in old}
    rows = []
    grid = lambda q: [round(v * 2) / 2 for v in q]
    for i, (a, b) in enumerate(told):
        got = new.get(i, []); ends = {}
        for _, x, y in got:
            for q in (x, y): ends[q] = ends.get(q, 0) + 1
        loose = [[v / 1e6 for v in q] for q, n in ends.items() if n == 1]
        start = min(loose, key=lambda q: math.dist(q, a), default=None)
        if start and math.dist(start, a) > 1.2: start = None
        end = min((q for q in loose if q != start), key=lambda q: math.dist(q, b), default=None) if start else None
        if start and mode == 'via': end = holes.get(i, end)
        rows.append(['F.Cu', a, grid(a), start, b, grid(b), end, got[0][0] if start else None, todo[i]['what']])
    open(out, 'w').write('[\n' + ',\n'.join(json.dumps(r) for r in rows) + '\n]\n') if mode else json.dump(rows, open(out, 'w'), indent=0)
    print(len(rows), 'clicks,', sum(r[3] is not None for r in rows), 'started,', sum(r[7] == '' for r in rows), 'without a net')


main(*sys.argv[1:])
