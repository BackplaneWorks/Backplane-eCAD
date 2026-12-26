"""KiCad's own router, driven by mouse and keys on a virtual screen, against ours.

live_drag.py record KICAD DIR CASES OUT.json [MODE] [SCREEN]   one board with a cell for each case; drags one segment of each and saves
live_drag.py drags PROBE OUT.json...                            the same drags with ours, compared to the nanometre
live_drag.py shoves PROBE OUT.json...                           the same for MODE 1, with all copper that was pushed aside
live_drag.py curves PROBE KICAD_CLI OUT.json...                 room made by ours for the paths KiCad saved, and KiCad's DRC on both boards

KICAD is the folder with bin/pcbnew of the version to compare with, PROBE a build of router_probe.live_drag.main. CASES is a
file of cases or a number: below 100 on the grid, up to 199 off it (odd ones at odd angles too), up to 299 with other copper
in the way, up to 399 next to a rounded corner (for `curves`), up to 499 right onto other copper,
up to 599 onto arcs, up to 699 onto rule areas, from 700 on with
rounded corners of their own (odd ones right onto other copper), from 800 on onto copper of several nets close together,
from 900 on onto tracks of several pieces and vias with leads on both layers, from 1000 on a via of that kind dragged onto
them, from 1100 on with rounded corners in its own tracks, from 1200 on
in those of the other nets instead, from 1300 on a track dragged onto such (for `shoves` in every MODE). MODE is KiCad's: 0 marks, 1 shoves, 2 walks around.
A case is {pts: [[x,y]..], seg: i, to: [x,y], extra: [KiCad text with %X,Y% points]}, in mm inside a cell of 12 x 10.
For MODE 1 the places the mouse went through are saved as way, as the result depends on them.
record needs Xvfb, libX11 and libXtst and writes in DIR only, which must not exist: a new KiCad with its own settings and
home, never the one that runs. 70 cases take about a minute; use another SCREEN for each run beside it.
"""
import ctypes as C, json, math, os, random, re, signal, struct, subprocess, sys, tempfile, time, zlib
from collections import Counter

W, H = 1920, 1200
KEYS = {'esc': 0xff1b, 'enter': 0xff0d, 'ctrl': 0xffe3, 'shift': 0xffe1, 'home': 0xff50}


class XImage(C.Structure):
    _fields_ = [('width', C.c_int), ('height', C.c_int), ('xoffset', C.c_int), ('format', C.c_int), ('data', C.c_void_p),
                ('byte_order', C.c_int), ('unit', C.c_int), ('bit_order', C.c_int), ('pad', C.c_int), ('depth', C.c_int),
                ('stride', C.c_int), ('bpp', C.c_int)]


class Screen:
    def __init__(self, n):
        self.name = ':%d' % n
        self.p = subprocess.Popen(['Xvfb', self.name, '-screen', '0', '%dx%dx24' % (W, H), '-nolisten', 'tcp'],
                                  stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.x, self.t = C.CDLL('libX11.so.6'), C.CDLL('libXtst.so.6')
        x = self.x
        x.XOpenDisplay.restype = C.c_void_p
        for f in ('XDefaultRootWindow', 'XKeysymToKeycode', 'XStringToKeysym'): getattr(x, f).restype = C.c_ulong
        x.XGetImage.restype = C.POINTER(XImage)
        for _ in range(100):
            self.d = x.XOpenDisplay(self.name.encode())
            if self.d: break
            time.sleep(0.1)
        self.d = C.c_void_p(self.d)
        self.root = C.c_ulong(x.XDefaultRootWindow(self.d))
        self.quiet = C.CFUNCTYPE(C.c_int, C.c_void_p, C.c_void_p)(lambda d, e: 0)
        x.XSetErrorHandler(self.quiet)

    def sync(self, wait=0.03):
        self.x.XSync(self.d, 0); time.sleep(wait)

    def move(self, x, y, wait=0.03):
        self.t.XTestFakeMotionEvent(self.d, -1, int(x), int(y), C.c_ulong(0)); self.sync(wait)

    def button(self, down, n=1):
        self.t.XTestFakeButtonEvent(self.d, n, down, C.c_ulong(0)); self.sync()

    def click(self, n=1):
        self.button(1, n); self.button(0, n)

    def key(self, *names, wait=0.05):
        codes = [self.x.XKeysymToKeycode(self.d, C.c_ulong(KEYS.get(k) or ord(k))) for k in names]
        for c in codes: self.t.XTestFakeKeyEvent(self.d, c, 1, C.c_ulong(0))
        for c in reversed(codes): self.t.XTestFakeKeyEvent(self.d, c, 0, C.c_ulong(0))
        self.sync(wait)

    def windows(self):
        """[(id, title, x, y, w, h)] of the mapped top windows, lowest first"""
        r, p, kids, n = C.c_ulong(), C.c_ulong(), C.POINTER(C.c_ulong)(), C.c_uint()
        self.x.XQueryTree(self.d, self.root, C.byref(r), C.byref(p), C.byref(kids), C.byref(n))
        out = []
        for i in range(n.value):
            w = C.c_ulong(kids[i])
            a = (C.c_long * 40)()
            self.x.XGetWindowAttributes(self.d, w, a)
            ints = C.cast(a, C.POINTER(C.c_int))
            name = C.c_char_p()
            self.x.XFetchName(self.d, w, C.byref(name))
            if ints[23] == 2 and ints[2] > 20: out.append((kids[i], (name.value or b'').decode('utf-8', 'replace'), *ints[0:4]))
        return out

    def focus(self, w):
        self.x.XSetInputFocus(self.d, C.c_ulong(w), 1, C.c_ulong(0)); self.sync()

    def place(self, w, x, y, wd, h):
        self.x.XMoveResizeWindow(self.d, C.c_ulong(w), x, y, wd, h); self.sync(0.5)

    def grab(self):
        """rows of BGRX bytes"""
        im = self.x.XGetImage(self.d, self.root, 0, 0, W, H, C.c_ulong(0xffffffff), 2)
        s = im.contents.stride
        raw = C.string_at(im.contents.data, s * H)
        return [raw[i * s:i * s + 4 * W] for i in range(H)]

    def png(self, path):
        rows = b''
        out = bytearray()
        for r in self.grab():
            line = bytearray(3 * W)
            line[0::3], line[1::3], line[2::3] = r[2::4], r[1::4], r[0::4]
            out += b'\0' + line
        def part(t, b): return struct.pack('>I', len(b)) + t + b + struct.pack('>I', zlib.crc32(t + b))
        open(path, 'wb').write(b'\x89PNG\r\n\x1a\n' + part(b'IHDR', struct.pack('>IIBBBBB', W, H, 8, 2, 0, 0, 0))
                               + part(b'IDAT', zlib.compress(bytes(out), 1)) + part(b'IEND', b''))

    def close(self):
        self.p.terminate(); self.p.wait()


def config(d, router, grid='0.5 mm'):
    c = d + '/config/10.99'
    os.makedirs(c, exist_ok=True)
    json.dump({'do_not_show_again': {k: True for k in ('zone_fill_warning', 'env_var_overwrite_warning', 'scaled_3d_models_warning',
               'data_collection_prompt', 'update_check_prompt', 'migrate_wrl_prompt')}, 'system': {'local_history_debounce': 0},
               'graphics': {'canvas_type': 2}, 'input': {'warp_mouse_on_move': False, 'center_on_zoom': False}, 'api': {'enable_server': False}},
              open(c + '/kicad_common.json', 'w'))
    json.dump({'window': {'grid': {'last_size_idx': 0, 'sizes': [{'name': '', 'x': grid, 'y': grid}], 'show': False}},
               'editing': {'magnetic_graphics': False, 'magnetic_pads': 0, 'magnetic_tracks': 0}, 'magnetic_items': {}, 'tools': {'pns': router}},
              open(c + '/pcbnew.json', 'w'))
    json.dump({}, open(c + '/kicad.json', 'w'))


def start(kicad, d, board, screen):
    env = dict(os.environ, DISPLAY=screen.name, GDK_BACKEND='x11', KICAD_CONFIG_HOME=d + '/config', HOME=d + '/home', XDG_RUNTIME_DIR=d + '/run',
               DBUS_SESSION_BUS_ADDRESS='disabled:', LIBGL_ALWAYS_SOFTWARE='1', NO_AT_BRIDGE='1', LC_ALL='C.UTF-8')
    for k in ('WAYLAND_DISPLAY', 'XAUTHORITY'): env.pop(k, None)
    os.makedirs(d + '/home', exist_ok=True); os.makedirs(d + '/run', mode=0o700, exist_ok=True)
    return subprocess.Popen([kicad + '/bin/pcbnew', board], env=env, stdout=open(d + '/kicad.log', 'w'), stderr=subprocess.STDOUT, start_new_session=True)


def stop(p):
    try: os.killpg(p.pid, signal.SIGTERM); p.wait(5)
    except Exception:
        try: os.killpg(p.pid, signal.SIGKILL)
        except ProcessLookupError: pass


CW, CH, COLS, ROWS = 12, 10, 10, 7


def settled(p, most=5):
    """waits until the process has done what the last event asked for: no time used in two looks, and nothing it waits for"""
    end = time.time() + most; was = None; quiet = 0
    while time.time() < end and quiet < 2:
        f = open('/proc/%d/stat' % p.pid).read().rsplit(')', 1)[1].split(); now = int(f[11]) + int(f[12])
        quiet = quiet + 1 if was is not None and now - was < 1 and f[0] == 'S' else 0
        was = now; time.sleep(0.012)


def uid(case, n): return '%08x-0000-4000-8000-%012x' % (case + 1, n)
def place(i, p): return (round(i % COLS * CW + p[0], 6), round(i // COLS * CH + p[1], 6))


def start_of(c):
    """where the mouse takes hold"""
    if 'grab' in c: return c['grab']
    a, b = c['pts'][c['seg']:c['seg'] + 2]; return [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2]


def board(cases):
    o = ['(kicad_pcb (version 20250216) (generator "pcbnew") (generator_version "9.99") (general (thickness 1.6)) (paper "A2")',
         '(layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user)) (setup) (net 0 "")']
    o += ['(net %d "n%d")' % (i + 1, i) for i in range(len(cases))]
    o += ['(net %d "b%d")' % (len(cases) + i + 1, i) for i in range(len(cases))]
    o.append('(gr_rect (start -1 -1) (end %d %d) (stroke (width 0.1) (type solid)) (fill no) (layer "Edge.Cuts") (uuid "%s"))' % (COLS * CW + 1, ROWS * CH + 1, uid(9999, 0)))
    for i, c in enumerate(cases):
        for k, (a, b) in enumerate(zip(c['pts'], c['pts'][1:])):
            a, b = place(i, a), place(i, b)
            if str(k) in c.get('mid', {}): o.append('(arc (start %.6f %.6f) (mid %.6f %.6f) (end %.6f %.6f) (width %g) (layer "F.Cu") (net %d) (uuid "%s"))' % (*a, *place(i, c['mid'][str(k)]), *b, c.get('w', 0.25), i + 1, uid(i, k))); continue
            o.append('(segment (start %.6f %.6f) (end %.6f %.6f) (width %g) (layer "F.Cu") (net %d) (uuid "%s"))' % (*a, *b, c.get('w', 0.25), i + 1, uid(i, k)))
        for k, t in enumerate(c.get('extra', [])):
            t = re.sub(r'%([-\d.]+),([-\d.]+)%', lambda m: '%.6f %.6f' % place(i, (float(m[1]), float(m[2]))), t)
            for word, by in (('OTHER', 0), ('THIRD', 1), ('FOURTH', 2)):
                n = (i + by) % len(cases); t = re.sub(r'\(net %s "NAME"\)' % word, '(net %d "b%d")' % (len(cases) + n + 1, n), t).replace(word, str(len(cases) + n + 1))
            t = t.replace('(net 0 "NAME")', '')
            o.append(t.replace('NET', str(i + 1)).replace('UUID', uid(i, 100 + k)))
    return '\n'.join(o) + ')\n'


def find(s):
    """the outline on the screen: origin and pixels per mm"""
    rows = s.grab()
    want = rows[H // 2][4 * (W // 2 - 100):4 * (W // 2 - 100) + 3]
    def inside(y, x): return rows[y][4 * x:4 * x + 3] == back
    # the board's own background is the colour most pixels of the canvas have
    back = Counter(rows[y][4 * x:4 * x + 3] for y in range(200, H - 100, 7) for x in range(400, 1400, 7)).most_common(1)[0][0]
    xs = [x for y in range(150, H - 60, 5) for x in range(345, W - 260) if inside(y, x)]
    ys = [y for y in range(120, H - 60) if sum(inside(y, x) for x in range(400, 1500, 11)) > 20]
    x0, x1, y0, y1 = min(xs), max(xs), min(ys), max(ys)
    k = ((x1 - x0 + 2) / (COLS * CW + 2) + (y1 - y0 + 2) / (ROWS * CH + 2)) / 2
    return x0 - 0.5 + k, y0 - 0.5 + k, k


def run(kicad, d, cases, router, screen):
    os.makedirs(d)
    f = d + '/t.kicad_pcb'
    open(f, 'w').write(board(cases)); before = os.stat(f).st_mtime_ns
    config(d, router)
    s = Screen(screen); p = start(kicad, d, f, s)
    try:
        for i in range(200):
            time.sleep(0.25)
            w = [x for x in s.windows() if x[4] > 600]
            if w: break
        time.sleep(1); settled(p, 20)
        s.place(w[-1][0], 0, 0, W, H); s.focus(w[-1][0]); time.sleep(1)
        s.move(900, 700); s.key('home', wait=1)
        # A message over the canvas, as when nothing was there to drag, moves the board down.
        def bar(): v = s.grab()[122][4 * 1000:4 * 1000 + 3]; return min(v) > 200
        spots = {}
        # The first drags after the start can miss: a few that are given up come before the real ones.
        for go, i, c in [(0, i, c) for i, c in enumerate(cases[:4])] + [(1, i, c) for i, c in enumerate(cases)]:
            m = place(i, start_of(c))
            e = place(i, c['to']) if 'to' in c else (m[0] + c['by'][0], m[1] + c['by'][1])
            for _ in range(3):
                s.key('esc'); now = bar()
                if now not in spots: s.move(900, 700, wait=0.2); spots[now] = find(s)
                ox, oy, k = spots[now]
                at = lambda p: (ox + p[0] * k, oy + p[1] * k)
                s.move(*at(m), wait=0.05); settled(p); s.key('d', wait=0.05); settled(p)
                if bar() == now: break
            way = [place(i, q) for q in c['way']] if 'way' in c else [(m[0] + (e[0] - m[0]) * t, m[1] + (e[1] - m[1]) * t) for t in (0.3, 0.7, 1, 1)]
            for q in way: s.move(*at(q), wait=0.03); settled(p)
            s.click() if go else s.key('esc')
            time.sleep(0.05); settled(p)
            # KiCad keeps the router's index from one drag to the next, and what an earlier case did to it decides which obstacle
            # comes first. After an undo and a redo it is built anew, as after opening the board.
            if go: s.key('ctrl', 'z'); settled(p); s.key('ctrl', 'y'); settled(p)
        s.move(900, 700); s.key('esc'); s.png(d + '/end.png')
        s.key('ctrl', 's', wait=1)
        for _ in range(40):
            if os.stat(f).st_mtime_ns != before: break
            time.sleep(0.25)
        else: raise SystemExit('not saved, see %s/end.png and kicad.log' % d)
        time.sleep(0.5)
    finally: stop(p); s.close()
    return open(f).read()


def tracks(text, whole_name=False):
    """{net: sorted [(x1 y1 x2 y2 width uuid)]} in nm"""
    out = {}
    for m in re.finditer(r'\((segment|arc)\s(.*?)\(uuid "([^"]*)"\)', text, re.S):
        v = {k: [round(float(t) * 1e6) for t in z.split()] for k, z in re.findall(r'\((start|mid|end|width) ([-\d. ]+)\)', m[2])}
        net = re.search(r'\(net "?(n?)([^")]*)"?\)', m[2]); net = '' if not net else net[1] + net[2] if whole_name else net[2]
        out.setdefault(net, []).append((*sorted([tuple(v['start']), tuple(v['end'])]), tuple(v.get('mid', ())), v['width'][0], m[3]))
    return {k: sorted(v) for k, v in out.items()}


def layers(text):
    """{uuid: layer} of the tracks and arcs"""
    return {m[2]: re.search(r'\(layer "([^"]*)"\)', m[1])[1] for m in re.finditer(r'\((?:segment|arc)\s(.*?)\(uuid "([^"]*)"\)', text, re.S)}


def barrels(text):
    """{uuid: size, drill and layers} of the vias"""
    return {m[2]: ' '.join(re.search(r'\(%s ([^)]*)\)' % k, m[1])[1] for k in ('size', 'drill', 'layers')) for m in re.finditer(r'\(via\s(.*?)\(uuid "([^"]*)"\)', text, re.S)}


def vias(text):
    """sorted [(x y net uuid)] in nm"""
    out = []
    for m in re.finditer(r'\(via\s(.*?)\(uuid "([^"]*)"\)', text, re.S):
        at = re.search(r'\(at ([-\d. ]+)\)', m[1])[1].split(); net = re.search(r'\(net "?([^")]*)"?\)', m[1])
        out.append((*[round(float(v) * 1e6) for v in at[:2]], net[1] if net else '', m[2]))
    return sorted(out)


def make(seed, n=70):
    r = random.Random(seed); D = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)]; out = []
    while len(out) < n:
        x, y, h = r.randint(4, 20) / 2, r.randint(4, 16) / 2, r.randrange(8)
        pts = [[x, y]]
        for _ in range(r.choice([1, 1, 2, 2, 3, 3, 4, 5])):
            k = r.randint(2, 8) / 2
            pts.append([pts[-1][0] + D[h][0] * k, pts[-1][1] + D[h][1] * k]); h = (h + r.choice([1, -1, 1, -1, 1, -1, 2, -2, 0])) % 8
        if not all(1.5 <= p[0] <= 10.5 and 1.5 <= p[1] <= 8.5 for p in pts) or len({tuple(p) for p in pts}) < len(pts): continue
        if crosses(pts): continue
        i = r.randrange(len(pts) - 1)
        m = [(pts[i][0] + pts[i + 1][0]) / 2, (pts[i][1] + pts[i + 1][1]) / 2]
        to = [round(2 * m[0] + r.randint(-5, 5)) / 2, round(2 * m[1] + r.randint(-5, 5)) / 2]
        if not (1 <= to[0] <= 11 and 1 <= to[1] <= 9) or to == m: continue
        c = {'pts': pts, 'seg': i, 'to': to, 'extra': []}
        for e in (0, -1):
            k = r.random()
            if k < 0.25: c['extra'].append('(via (at %%%g,%g%%) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net NET) (uuid "UUID"))' % tuple(pts[e]))
        out.append(c)
    return out


def odd(seed):
    """tracks at any angle and off the grid, some of other widths"""
    r = random.Random(seed); out = []
    for c in make(seed + 1000, 140):
        if len(out) == 70: break
        k = seed % 2
        c['pts'] = [[round(v + (r.uniform(-0.3, 0.3) if k else 0.0), 6) for v in p] for p in c['pts']]
        if not k:
            d = round(r.uniform(-0.2, 0.2), 6); e = round(r.uniform(-0.2, 0.2), 6); c['pts'] = [[round(p[0] + d, 6), round(p[1] + e, 6)] for p in c['pts']]
        c['extra'] = []; c['w'] = r.choice([0.15, 0.25, 0.4])
        if not crosses(c['pts']): out.append(c)
    return out


def blocked(seed):
    """the same with other copper in the way"""
    r = random.Random(seed); out = []
    for c in make(seed + 2000, 110):
        if len(out) == 70: break
        obs = []
        for _ in range(60):
            if len(obs) == 1 + seed % 3: break
            a = (r.randint(2, 22) / 2, r.randint(2, 18) / 2); k = r.randrange(3)
            b = a if k == 0 else (a[0] + r.randint(-4, 4) / 2, a[1]) if k == 1 else (a[0], a[1] + r.randint(-4, 4) / 2)
            if k and a == b or not (1 <= b[0] <= 11 and 1 <= b[1] <= 9): continue
            if min(gap(a, b, p, q) for p, q in zip(c['pts'], c['pts'][1:])) < 0.75: continue
            obs.append('(via (at %%%g,%g%%) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net 0) (uuid "UUID"))' % a if k == 0 else
                       '(segment (start %%%g,%g%%) (end %%%g,%g%%) (width 0.25) (layer "F.Cu") (net 0) (uuid "UUID"))' % (*a, *b))
        if obs: c['extra'] += obs; out.append(c)
    return out


def walled(seed, n=70):
    """dragged right onto other copper: vias, tracks at 45 and 90 degrees and pads"""
    r = random.Random(seed); out = []
    for c in make(seed + 4000, 260 if n == 70 else 1500):
        if len(out) == n: break
        obs = []; x, y = c['to']
        for t in range(40):
            if len(obs) == 1 + seed % 3: break
            near = 0.5 if not obs else 2
            a = (round(x + r.uniform(-near, near), 3), round(y + r.uniform(-near, near), 3)); k = r.randrange(4); h = r.choice([(1, 0), (0, 1), (1, 1), (1, -1)]); l = r.randint(1, 3) / 2
            b = a if k in (0, 3) else (round(a[0] + h[0] * l, 3), round(a[1] + h[1] * l, 3))
            if not all(1 <= v[0] <= 11 and 1 <= v[1] <= 9 for v in (a, b)): continue
            if min(gap(a, b, p, q) for p, q in zip(c['pts'], c['pts'][1:])) < 0.95: continue
            if k == 0: obs.append('(via (at %%%.3f,%.3f%%) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net 0) (uuid "UUID"))' % a)
            elif k == 3: obs.append('(footprint "p" (layer "F.Cu") (uuid "UUID") (at %%%.3f,%.3f%%) (pad "1" smd %s (at 0 0) (size %s) (layers "F.Cu")%s))' % (*a, *r.choice([('rect', '0.8 0.5', ''), ('circle', '0.7 0.7', ''), ('oval', '0.9 0.5', ''), ('roundrect', '0.8 0.6', ' (roundrect_rratio 0.25)')])))
            else: obs.append('(segment (start %%%.3f,%.3f%%) (end %%%.3f,%.3f%%) (width 0.25) (layer "F.Cu") (net 0) (uuid "UUID"))' % (*a, *b))
        if obs: c['extra'] += obs; out.append(c)
    return out


def crowded(seed):
    """dragged right onto two to four pads, vias and tracks of several nets close together"""
    r = random.Random(seed); out = []
    for c in make(seed + 7000, 900):
        if len(out) == 70: break
        obs = []; x, y = c['to']; far = []
        for t in range(80):
            if len(obs) == 2 + seed % 3: break
            m = (x, y) if not far else r.choice(far); near = 0.4 if not far else 1.3
            a = (round(m[0] + r.uniform(-near, near), 3), round(m[1] + r.uniform(-near, near), 3)); k = r.randrange(4); h = r.choice([(1, 0), (0, 1), (1, 1), (1, -1)]); l = r.randint(1, 3) / 2
            b = a if k in (0, 3) else (round(a[0] + h[0] * l, 3), round(a[1] + h[1] * l, 3)); net = r.choice(['OTHER', 'THIRD', 'FOURTH', '0'])
            if not all(1 <= v[0] <= 11 and 1 <= v[1] <= 9 for v in (a, b)): continue
            if min(gap(a, b, p, q) for p, q in zip(c['pts'], c['pts'][1:])) < 0.95: continue
            if any(math.dist(a, v) < 0.75 or math.dist(b, v) < 0.75 for v in far): continue
            far += [a, b]
            if k == 0: obs.append('(via (at %%%.3f,%.3f%%) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net %s) (uuid "UUID"))' % (*a, net))
            elif k == 3: obs.append('(footprint "p" (layer "F.Cu") (uuid "UUID") (at %%%.3f,%.3f%%) (pad "1" smd %s (at 0 0) (size %s) (layers "F.Cu")%s (net %s "NAME")))' % (*a, *r.choice([('rect', '0.8 0.5', ''), ('circle', '0.7 0.7', ''), ('oval', '0.9 0.5', ''), ('roundrect', '0.8 0.6', ' (roundrect_rratio 0.25)')]), net))
            else: obs.append('(segment (start %%%.3f,%.3f%%) (end %%%.3f,%.3f%%) (width 0.25) (layer "F.Cu") (net %s) (uuid "UUID"))' % (*a, *b, net))
        if len(obs) > 1: c['extra'] += obs; out.append(c)
    return out


def corner(r, c, p, q):
    """the rounded corner of 45 degrees at `c` between tracks from `p` and to `q`: where it starts, its middle and its end"""
    s = r.choice([0.1, 0.15, 0.19] if min(math.dist(p, c), math.dist(q, c)) < 0.45 else [0.2, 0.3]); u, v = ([(w[j] - c[j]) / math.dist(w, c) for j in (0, 1)] for w in (p, q))
    e, g = ([round(c[j] + s * w[j], 6) for j in (0, 1)] for w in (u, v)); half = math.radians(67.5); far = s / math.cos(half) - s * math.tan(half)
    return e, [round(c[j] + far * (u[j] + v[j]) / math.hypot(u[0] + v[0], u[1] + v[1]), 6) for j in (0, 1)], g


def crowd(r, to, copper, soft=False):
    """copper of up to three other nets around a place, clear of what is there; with `soft` their tracks have rounded corners"""
    D = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)]; x, y = to; obs = []; nets = ['OTHER', 'THIRD', 'FOURTH']
    for t in range(120):
        if not nets: break
        h = r.randrange(8); at = (round(x + r.uniform(-1.2, 1.2), 3), round(y + r.uniform(-1.2, 1.2), 3)); layer = 0; new = []; mine = []; last = None
        pad = lambda p: '(footprint "p" (layer "F.Cu") (uuid "UUID") (at %%%.3f,%.3f%%) (pad "1" smd roundrect (at 0 0) (size 0.7 0.6) (layers "F.Cu") (roundrect_rratio 0.25) (net %s "NAME")))' % (*p, nets[0])
        if r.random() < 0.3: new.append(pad(at)); mine.append(((0,), at, at, 0.7))
        for k in range(r.randint(1, 4)):
            l = r.randint(1, 4) * 0.4; b = (round(at[0] + D[h][0] * l, 3), round(at[1] + D[h][1] * l, 3))
            piece = lambda p, m, q: '(%s (start %%%.6f,%.6f%%)%s (end %%%.6f,%.6f%%) (width 0.25) (layer "%s") (net %s) (uuid "UUID"))' % ('arc' if m else 'segment', *p, ' (mid %%%.6f,%.6f%%)' % tuple(m) if m else '', *q, ('F.Cu', 'B.Cu')[layer], nets[0])
            if soft and last:
                e, m, g = corner(r, at, last, b); new[-1:] = [piece(last, None, e), piece(e, m, g), piece(g, None, b)]; last = g
            elif soft: new.append(piece(at, None, b)); last = at
            else: new.append('(segment (start %%%.3f,%.3f%%) (end %%%.3f,%.3f%%) (width 0.25) (layer "%s") (net %s) (uuid "UUID"))' % (*at, *b, ('F.Cu', 'B.Cu')[layer], nets[0]))
            mine.append(((layer,), at, b, 0.25)); at = b
            if r.random() < 0.4: new.append('(via (at %%%.3f,%.3f%%) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net %s) (uuid "UUID"))' % (*at, nets[0])); mine.append(((0, 1), at, at, 0.6)); layer = 1 - layer; last = None
            h = (h + r.choice([-1, 1])) % 8
        if not layer and mine[-1][1] != mine[-1][2] and r.random() < 0.3: new.append(pad(at)); mine.append(((0,), at, at, 0.7))
        if not all(1 <= v[0] <= 11 and 1 <= v[1] <= 9 for m in mine for v in m[1:3]): continue
        if any(set(p[0]) & set(q[0]) and gap(*p[1:3], *q[1:3]) < (p[3] + q[3]) / 2 + 0.21 for p in mine for q in copper): continue
        copper += mine; obs += new; nets.pop(0)
    return obs if len(nets) < 2 else None


def joined(seed):
    """dragged onto joined copper: tracks of two or three pieces, vias with a track on either side, ends on pads"""
    r = random.Random(seed); out = []
    for c in make(seed + 9000, 1500):
        if len(out) == 70: break
        obs = crowd(r, c['to'], [((0, 1), a, b, 0.6) for a, b in zip(c['pts'], c['pts'][1:])], seed >= 1300)
        if obs is not None: c['extra'] += obs; out.append(c)
    return out


def landing(seed):
    """a via with up to four leads on both layers, dragged onto joined copper; `drag` is the via's place in `extra`; from
    1100 on its tracks have rounded corners"""
    piece = lambda p, q, m, layer: '(%s (start %%%g,%g%%)%s (end %%%g,%g%%) (width 0.25) (layer "%s") (net NET) (uuid "UUID"))' % (
        'arc' if m else 'segment', *p, ' (mid %%%g,%g%%)' % tuple(m) if m else '', *q, ('F.Cu', 'B.Cu')[layer])
    r = random.Random(seed); out = []; D = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)]
    while len(out) < 70:
        at = (r.randint(8, 16) / 2, r.randint(8, 12) / 2); to = [at[0] + r.randint(-5, 5) / 2, at[1] + r.randint(-5, 5) / 2]
        if tuple(to) == at or not (1.5 <= to[0] <= 10.5 and 1.5 <= to[1] <= 8.5): continue
        obs = ['(via (at %%%g,%g%%) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net NET) (uuid "UUID"))' % at]; copper = [((0, 1), at, at, 0.6)]
        for h in r.sample(range(8), r.choice([0, 1, 1, 2, 2, 2, 3, 4])):
            layer = r.randrange(2); p = at
            for k in range(r.randint(1, 3)):
                l = r.randint(2, 5) / 2; q = (p[0] + D[h][0] * l, p[1] + D[h][1] * l)
                if 1100 <= seed < 1200 and k:
                    # The corner of 45 degrees between the last piece and this one.
                    s = r.choice([0.2, 0.3, 0.4]); (_, o, c, _), obs[-1:] = copper[-1], []
                    u = [(o[j] - c[j]) / math.dist(o, c) for j in (0, 1)]; v = [(q[j] - c[j]) / math.dist(q, c) for j in (0, 1)]
                    e, g = ([round(c[j] + s * w[j], 6) for j in (0, 1)] for w in (u, v)); half = math.radians(67.5); far = s / math.cos(half) - s * math.tan(half)
                    m = [round(c[j] + far * (u[j] + v[j]) / math.hypot(u[0] + v[0], u[1] + v[1]), 6) for j in (0, 1)]
                    obs += [piece(first, e, None, layer), piece(e, g, m, layer)]; first = g
                else: first = p
                obs.append(piece(first, q, None, layer)); copper.append(((layer,), p, q, 0.25)); p = q
                h = (h + r.choice([-1, 1])) % 8
        if not all(1 <= v[0] <= 11 and 1 <= v[1] <= 9 for m in copper for v in m[1:3]): continue
        other = crowd(r, to, copper, seed >= 1200)
        if other is not None: out.append({'pts': [], 'seg': 0, 'drag': 0, 'grab': list(at), 'to': to, 'extra': obs + other})
    return out


def bent(seed):
    """dragged right onto arcs of another net, or onto rule areas without tracks"""
    r = random.Random(seed); out = []; area = seed >= 600
    for c in make(seed + 5000, 400):
        if len(out) == 70: break
        obs = []; x, y = c['to']
        for t in range(60):
            if len(obs) == 1 + seed % 2: break
            near = 0.5 if not obs else 2
            m = (x + r.uniform(-near, near), y + r.uniform(-near, near)); t0 = r.uniform(0, 2 * math.pi)
            if area:
                k = r.randrange(4); w, h = r.uniform(0.3, 1.1), r.uniform(0.3, 1.1)
                q = ([(-w, -h), (w, -h), (w, h), (-w, h)] if k == 0 else [(-w, -h), (w, -h), (w, 0), (0, 0), (0, h), (-w, h)] if k == 1 else
                     [(w * math.cos(t0 + i * 2 * math.pi / 3), h * math.sin(t0 + i * 2 * math.pi / 3)) for i in range(3)] if k == 2 else
                     [(w * math.cos(t0 + i * math.pi / 3), w * math.sin(t0 + i * math.pi / 3)) for i in range(6)])
                edge = [(round(m[0] + a, 3), round(m[1] + b, 3)) for a, b in q]; edge.append(edge[0]); room = 0.4
            else:
                R = r.uniform(0.4, 1.8); turn = r.choice([math.pi / 2, math.pi / 2, math.pi, r.uniform(0.5, 5.5)]) * r.choice([1, -1])
                if r.random() < 0.5: t0 = r.randrange(8) * math.pi / 4
                o = (m[0] - R * math.cos(t0 + turn / 2), m[1] - R * math.sin(t0 + turn / 2))
                edge = [(round(o[0] + R * math.cos(t0 + turn * i / 16), 6), round(o[1] + R * math.sin(t0 + turn * i / 16), 6)) for i in range(17)]; room = 0.95
            if not all(1 <= v[0] <= 11 and 1 <= v[1] <= 9 for v in edge): continue
            if any(gap(a, b, p, q) < room for a, b in zip(edge, edge[1:]) for p, q in zip(c['pts'], c['pts'][1:])): continue
            if area and any(holds(edge, p) for p in c['pts']): continue
            if area: obs.append('(zone (net 0) (net_name "") (layer "F.Cu") (uuid "UUID") (hatch edge 0.5) (connect_pads (clearance 0)) (min_thickness 0.25) (keepout (tracks not_allowed) (vias allowed) (pads allowed) (copperpour allowed) (footprints allowed)) (fill (thermal_gap 0.5) (thermal_bridge_width 0.5)) (polygon (pts %s)))' % ' '.join('(xy %%%.3f,%.3f%%)' % v for v in edge[:-1]))
            else: obs.append('(arc (start %%%.6f,%.6f%%) (mid %%%.6f,%.6f%%) (end %%%.6f,%.6f%%) (width %g) (layer "F.Cu") (net 0) (uuid "UUID"))' % (*edge[0], *edge[8], *edge[16], r.choice([0.2, 0.25, 0.4])))
        if obs: c['extra'] += obs; out.append(c)
    return out


def rounded(seed):
    """tracks with rounded corners; every other seed right onto other copper"""
    r = random.Random(seed); out = []
    for c in walled(seed, 280) if seed % 2 else make(seed + 6000, 400):
        if len(out) == 70: break
        p, i = c['pts'], c['seg']; new = [p[0]]; mid = {}; seg = 0
        for k in range(1, len(p) - 1):
            a, b = ([(q[j] - p[k][j]) / math.dist(p[k], q) for j in (0, 1)] for q in (p[k - 1], p[k + 1])); t = r.choice([0.2, 0.3, 0.4]) * min(math.dist(p[k], p[k - 1]), math.dist(p[k], p[k + 1]))
            half = math.acos(max(-1, min(1, a[0] * b[0] + a[1] * b[1]))) / 2
            if r.random() < 0.3 or half > 1.5: new.append(p[k]); seg = len(new) - 1 if k == i else seg; continue
            to = [(a[j] + b[j]) / math.hypot(a[0] + b[0], a[1] + b[1]) for j in (0, 1)]; d = t / math.cos(half) - t * math.tan(half)
            mid[str(len(new))] = [round(p[k][j] + d * to[j], 6) for j in (0, 1)]
            new += [[round(p[k][j] + t * v[j], 6) for j in (0, 1)] for v in (a, b)]
            if k == i: seg = len(new) - 1
        new.append(p[-1])
        # KiCad takes a short track by its end, and along itself only the rounding of the mouse would show.
        a, b = new[seg:seg + 2]; e = c['to']; l = math.dist(a, b)
        if l < 1.2 or abs((b[0] - a[0]) * (e[1] - a[1]) - (b[1] - a[1]) * (e[0] - a[0])) < 0.2 * l: continue
        if mid: c.update(pts=new, mid=mid, seg=seg); out.append(c)
    return out


def holds(ring, p):
    n = 0
    for a, b in zip(ring, ring[1:]): n += (a[1] > p[1]) != (b[1] > p[1]) and p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
    return n % 2 == 1


def gap(a, b, c, d):
    def pt(p, a, b):
        x, y = b[0] - a[0], b[1] - a[1]; l = x * x + y * y; t = 0 if l == 0 else max(0, min(1, ((p[0] - a[0]) * x + (p[1] - a[1]) * y) / l))
        return math.hypot(p[0] - a[0] - t * x, p[1] - a[1] - t * y)
    def side(a, b, c): return (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    if side(a, b, c) * side(a, b, d) < 0 and side(c, d, a) * side(c, d, b) < 0: return 0
    return min(pt(a, c, d), pt(b, c, d), pt(c, a, b), pt(d, a, b))


def crosses(p):
    def side(a, b, c): return (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    def on(a, b, c): return side(a, b, c) == 0 and min(a[0], b[0]) <= c[0] <= max(a[0], b[0]) and min(a[1], b[1]) <= c[1] <= max(a[1], b[1])
    for i in range(len(p) - 1):
        for j in range(i + 2, len(p) - 1):
            a, b, c, d = p[i], p[i + 1], p[j], p[j + 1]
            if side(a, b, c) * side(a, b, d) < 0 and side(c, d, a) * side(c, d, b) < 0 or on(a, b, c) or on(a, b, d) or on(c, d, a) or on(c, d, b): return True
    return False


def corners(seed):
    """paths dragged beside a rounded corner of another net"""
    r = random.Random(seed); out = []
    for _ in range(70):
        w = r.choice([0.2, 0.25, 0.4]); R = round(r.uniform(0.7, 2.5), 2); k = R * (1 - math.sqrt(.5)); d = r.choice([0.5, 0.45, 0.55]); s = r.choice(['inside', 'inside', 'outside'])
        track = lambda a, b: '(segment (start %%%g,%g%%) (end %%%g,%g%%) (width %g) (layer "F.Cu") (net OTHER) (uuid "UUID"))' % (*a, *b, w)
        via = lambda a: '(via (at %%%g,%g%%) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net OTHER) (uuid "UUID"))' % a
        extra = [track((0.5, 5), (6 - R, 5)), '(arc (start %%%g,5%%) (mid %%%.6f,%.6f%%) (end %%6,%g%%) (width %g) (layer "F.Cu") (net OTHER) (uuid "UUID"))' % (6 - R, 6 - k, 5 + k, 5 + R, w),
                 track((6, 5 + R), (6, 9.6)), via((0.5, 5)), via((6, 9.6))]
        if s == 'inside': pts = [[2.5, 5 + d], [6 - d, 8.5]]; to = r.choice([[5, 6], [5.5, 5.5], [6, 5], [4.5, 6.5]])
        else: pts = [[5, 2], [9, 6]]; to = r.choice([[5, 6], [5.5, 5.5], [6, 5]])
        out.append(dict(name=f'{s} r{R} w{w} d{d}', pts=pts, seg=0, to=to, extra=extra))
    return out


def whole(theirs, ours):
    """An arc that KiCad cut in pieces, where the cursor was nearest or the line crosses it, is the same copper as the one arc of ours."""
    v = [(tuple(a), tuple(b), tuple(m), w, u) for a, b, m, w, u in theirs]
    for a, b, m, w, _ in ours:
        if not m or any(x[:2] == (a, b) for x in v): continue
        (x1, y1), (x2, y2), (x3, y3) = a, m, b; q = 2 * (x1 * (y2 - y3) + x2 * (y3 - y1) + x3 * (y1 - y2))
        if not q: continue
        s = [p[0] ** 2 + p[1] ** 2 for p in (a, m, b)]
        c = ((s[0] * (y2 - y3) + s[1] * (y3 - y1) + s[2] * (y1 - y2)) / q, (s[0] * (x3 - x2) + s[1] * (x1 - x3) + s[2] * (x2 - x1)) / q)
        # Every end of a piece lies on the arc, as far from its centre as its own ends, and a very short piece is a straight track.
        on = lambda p: abs(math.dist(c, p) - math.dist(c, a)) < 2000
        part = [x for x in v if on(x[0]) and on(x[1]) and (x[2] and on(x[2]) or not x[2] and math.dist(*x[:2]) < 100000)]
        chain = []; at = tuple(a)
        while at != tuple(b):
            n = next((x for x in sorted(part, key=lambda x: not x[2]) if at in x[:2] and x not in chain), None)
            if not n: break
            chain.append(n); at = n[1] if n[0] == at else n[0]
        if at == tuple(b): v = [z for z in v if z not in chain] + [(a, b, m, w, '')]
    return v


def drags(probe, files):
    for f in files:
        d = json.load(open(f)); cases = d['cases']; text = board(cases)
        was = tracks(text); ok = near = still = 0; bad = []
        with tempfile.TemporaryDirectory() as t:
            open(t + '/b.kicad_pcb', 'w').write(text)
            def go(moves):
                json.dump(moves, open(t + '/m.json', 'w'))
                return subprocess.run([probe, t + '/b.kicad_pcb', t + '/m.json'], capture_output=True, text=True)
            mv = []; paths = []
            for i, c in enumerate(cases):
                e = place(i, c['to']); mv.append({'seed': uid(i, c['seg']), 'x': round(e[0] * 1e6), 'y': round(e[1] * 1e6)})
            r = go(mv)
            # The mouse as it went in KiCad, on its grid of half a millimetre: halfway places could have gone either way,
            # and KiCad passes over places when it is behind.
            for down, stops in [(d, s) for d in (0, 1) for s in ((0, 0.3, 0.7, 1), (0, 0.7, 1), (0, 0.3, 1), (0, 1))]:
                more = []
                for i, c in enumerate(cases):
                    a, b = c['pts'][c['seg']:c['seg'] + 2]; m = [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2]
                    grid = lambda p: [round(1e6 * v) for v in place(i, [(math.ceil(2 * v - 0.5 - 1e-9) if down else math.floor(2 * v + 0.5 + 1e-9)) / 2 for v in p])]
                    more.append(dict(mv[i], mouse=[grid([m[k] + (c['to'][k] - m[k]) * t for k in (0, 1)]) for t in stops]))
                paths.append(go(more))
        if r.returncode: print(f, 'exit', r.returncode, r.stderr[-500:]); continue
        def rows(r):
            o = {}
            for l in r.stdout.splitlines(): k, *w = l.split(); o.setdefault(int(k), []).append(w)
            return o
        out = rows(r); paths = [rows(p) for p in paths]
        # by index in the saved file a net without its name is by number
        key = lambda k: str(k) if str(k) in d['after'] else str(k + 1)
        for i, c in enumerate(cases):
            def after(ws):
                mine = [(tuple(a), tuple(b), tuple(m), w, u) for a, b, m, w, u in was[str(i + 1)]]
                for w in ws:
                    if w[0] == '-': mine = [x for x in mine if x[4] != w[1]]
                    if w[0] == '+': n = list(map(int, w[1:])); mine.append((*sorted([(n[0], n[1]), (n[2], n[3])]), (), n[4], ''))
                return mine
            mine = after(out.get(i, []))
            S = lambda v: sorted((tuple(x[0]), tuple(x[1]), x[3]) for x in v)
            a, b = S(mine), S(whole(d['after'].get(str(i), []), mine))
            if a == b: ok += 1; continue
            # Where the way on is blocked KiCad halves back from the last place that worked, so where it ends depends on how
            # the mouse went there. Ours looks for the farthest place. The same way there must give the same line, but
            # for a few nanometres: what halving rounds off grows along the legs of a hull that are neither straight nor at 45 degrees.
            def close(v): return len(v) == len(b) and all(math.dist(p, q) <= 10 for x, y in zip(v, b) for p, q in zip(x[:2], y[:2]))
            if any(close(S(after(p.get(i, [])))) for p in paths): near += 1; continue
            if b == S([(tuple(p), tuple(q), tuple(m), w, u) for p, q, m, w, u in was[str(i + 1)]]): still += 1; bad.append((i, c, a, b, 'KiCad left it'))
            else: bad.append((i, c, a, b, out.get(i, [['?']])[0][0]))
        print(f, ok, 'of', len(cases), 'the same,', near, 'the same by the way of the mouse,', still, 'not moved by KiCad')
        for i, c, a, b, how in bad[:int(os.environ.get('MAX', 8))]:
            ox, oy = place(i, (0, 0)); sh = lambda s: ' '.join('(%g,%g)-(%g,%g)' % (p[0] / 1e6 - ox, p[1] / 1e6 - oy, q[0] / 1e6 - ox, q[1] / 1e6 - oy) for p, q, w in s)
            print('  ', i, c.get('name', ''), c['pts'], 'seg', c['seg'], 'to', c['to'], how, len(c.get('extra', [])), '\n      kicad', sh(b), '\n      ours ', sh(a))


def stepped(c):
    """the case with the places of the mouse, all on the grid: what gives way depends on each of them"""
    m = start_of(c)
    e = c['to'] if 'to' in c else [m[0] + c['by'][0], m[1] + c['by'][1]]
    return dict(c, to=e, way=c.get('way') or [[math.floor(2 * (m[k] + (e[k] - m[k]) * t) + 0.5) / 2 for k in (0, 1)] for t in (0.3, 0.7, 1, 1)])


def shoves(probe, files):
    """drags that push other copper aside: all copper of each cell must be the same, also of the nets that were not dragged"""
    for f in files:
        d = json.load(open(f)); cases = d['cases']; n = len(cases); text = board(cases); seen = Counter(); bad = []
        name = lambda k: '' if k in ('', '-', '0') else k if not k.isdigit() else 'n%d' % (int(k) - 1) if int(k) <= n else 'b%d' % (int(k) - n - 1)
        def copper(text):
            t = [(*sorted([tuple(a), tuple(b)]), tuple(m), w, k) for k, v in tracks(text, True).items() for a, b, m, w, u in v]
            return t, [(x, y, name(k)) for x, y, k, u in vias(text)]
        cell = lambda p: int(p[0] // (CW * 1e6)) + COLS * int(p[1] // (CH * 1e6))
        def cells(ts, vs, exact=False):
            o = [[] for _ in range(n)]
            for t in ts:
                k = cell(t[0])
                if k < n: o[k].append(('t', *t[:2], t[3], *([t[2], t[5]] if exact else []), name(t[4])))
            for v in vs:
                k = cell(v)
                if k < n: o[k].append(('v', *v[:2], *([v[3]] if exact else []), v[2]))
            # Where copper of two nets touched from the start KiCad gives both one net: only the dragged one keeps its name here.
            if exact: return [sorted(c) for c in o]
            return [sorted((*x[:-1], x[-1] if x[-1] == 'n%d' % i else 'other') for x in c) for i, c in enumerate(o)]
        # `exact` also takes each net by its own name, layers, midpoints of arcs, and size and drill of vias. Older recordings lack some.
        lay = layers(text); saved = d.get('layers'); at = {(tuple(a), tuple(b)): lay[u] for v in tracks(text).values() for a, b, m, w, u in v}; L = lambda u: lay[u] if saved else ''; bar = barrels(text); drills = d.get('barrels'); B = lambda u: bar[u] if drills else ''
        was_t = {u: (tuple(a), tuple(b), tuple(m), w, name(k), L(u)) for k, v in tracks(text, True).items() for a, b, m, w, u in v}; was_v = {u: (x, y, name(k), B(u)) for x, y, k, u in vias(text)}
        old = cells(was_t.values(), was_v.values()); kept = {name(k): v for k, v in tracks(text, True).items()}
        # Arcs that KiCad cut in pieces are whole again, as in `drags`.
        theirs, strict = (cells([(tuple(a), tuple(b), tuple(m), w, k, (saved.get(u) or at.get((tuple(a), tuple(b)))) if saved else '') for k, v in d['tracks'].items() for a, b, m, w, u in whole(v, kept.get(k, []))], [(*v[:3], drills[v[3]] if drills else '') for v in d['vias']], e) for e in (False, True))
        # As in `drags`: halfway places of the grid either way, and places KiCad passed over; the first is the way as recorded.
        with tempfile.TemporaryDirectory() as t:
            open(t + '/b.kicad_pcb', 'w').write(text); runs = []
            # KiCad starts with a drag to the place of the grab. Without the places kept (`way`) ties of the grid could go either way.
            for down, stops in [(0, None), (1, None)] + [(d, s) for s in ((0.3, 0.7, 1), (0.3, 1), (0.7, 1), (1,)) for d in (0, 1)]:
                mv = []
                for i, c in enumerate(cases):
                    m = start_of(c); nm = lambda p: [round(1e6 * v) for v in place(i, p)]
                    grid = lambda p: nm([(math.ceil(2 * v - 0.5 - 1e-9) if down else math.floor(2 * v + 0.5 + 1e-9)) / 2 for v in p])
                    way = [grid(p) for p in c['way']] if 'way' in c and stops is None else [grid([m[k] + (c['to'][k] - m[k]) * s for k in (0, 1)]) for s in stops or (0.3, 0.7, 1)]
                    mv.append({'seed': uid(i, 100 + c['drag'] if 'drag' in c else c['seg']), 'x': 0, 'y': 0, 'shove': d['mode'] == 1, 'mouse': [nm(m)] + way})
                json.dump(mv, open(t + '/m.json', 'w')); r = subprocess.run([probe, t + '/b.kicad_pcb', t + '/m.json'], capture_output=True, text=True)
                if r.returncode: print(f, 'exit', r.returncode, r.stderr[-500:]); return
                rows = {}
                for l in r.stdout.splitlines(): k, *w = l.split(); rows.setdefault(int(k), []).append(w)
                out = []
                for i in range(n):
                    ts = {u: v for u, v in was_t.items() if u[:8] == uid(i, 0)[:8]}; vs = {u: v for u, v in was_v.items() if u[:8] == uid(i, 0)[:8]}; j = 0
                    for w in rows[i]:
                        if w[0] == '-': del ts[w[1]]
                        if w[0] == '+': q = list(map(int, w[1:6])); j += 1; ts[j] = (*sorted([(q[0], q[1]), (q[2], q[3])]), (), q[4], w[6], w[7] if saved else '')
                        if w[0] == 'a': q = list(map(int, w[1:8])); j += 1; ts[j] = (*sorted([(q[0], q[1]), (q[4], q[5])]), (q[2], q[3]), q[6], w[8], w[9] if saved else '')
                        if w[0] == 'v' and w[2] == '(at': w[2:5] = [round(float(q.strip(')')) * 1e6) for q in w[3:5]]
                        if w[0] == 'v': vs[w[1]] = (int(w[2]), int(w[3]), name(w[4]), B(w[1]))
                    out.append((cells(ts.values(), vs.values())[i], rows[i][0][0], cells(ts.values(), vs.values(), True)[i]))
                runs.append(out)
        for i, c in enumerate(cases):
            how = 'other copper moved' if [x for x in theirs[i] if x[-1] != 'n%d' % i] != [x for x in old[i] if x[-1] != 'n%d' % i] else 'only the line moved' if theirs[i] != old[i] else 'KiCad left it'
            hit = next((k for k, r in enumerate(runs) if r[i][0] == theirs[i]), None)
            seen[how, 'same' if hit == 0 else 'same with halves of the grid the other way' if hit == 1 else 'same by the way of the mouse' if hit is not None else 'ours refused' if runs[0][i][1] == 'same' else 'different'] += 1
            if hit is not None:
                exact = runs[hit][i][2] == strict[i]; seen['exact' + ('' if saved and drills else ', no layers recorded'), ('same' if hit == 0 else 'same, mouse not as recorded') if exact else 'different'] += 1
                if not exact: print('   not exact', i, 'kicad', [x for x in strict[i] if x not in runs[hit][i][2]], 'ours', [x for x in runs[hit][i][2] if x not in strict[i]])
            if hit is None: bad.append((i, c, how, theirs[i], runs[0][i][0], runs[0][i][1]))
        print(f, n, 'cases:', '; '.join('%s: %d %s' % (a, k, b) for (a, b), k in sorted(seen.items())))
        for i, c, how, a, b, w in bad[:int(os.environ.get('MAX', 8))]:
            ox, oy = place(i, (0, 0)); sh = lambda s: ' '.join('%s(%g,%g)-(%g,%g)' % (x[-1] + ' ' if x[-1] != 'n%d' % i else '', x[1][0] / 1e6 - ox, x[1][1] / 1e6 - oy, x[2][0] / 1e6 - ox, x[2][1] / 1e6 - oy) if x[0] == 't' else '%s via (%g,%g)' % (x[-1], x[1] / 1e6 - ox, x[2] / 1e6 - oy) for x in s)
            print('  ', i, c['pts'], 'seg', c['seg'], 'to', c['to'], how, '| ours', w, '\n      was  ', sh([x for x in old[i] if x[-1] != 'n%d' % i]), '\n      kicad', sh([x for x in a if x not in b]), '\n      ours ', sh([x for x in b if x not in a]))


def item(t, i, net):
    o = place(i, (0, 0)); p = lambda q: '%%%.6f,%.6f%%' % (q[0] / 1e6 - o[0], q[1] / 1e6 - o[1])
    return '(%s (start %s)%s (end %s) (width %g) (layer "F.Cu") (net %s) (uuid "UUID"))' % ('arc' if t[2] else 'segment', p(t[0]), ' (mid %s)' % p(t[2]) if t[2] else '', p(t[1]), t[3] / 1e6, net)

def drc(cli, text, t, name):
    """the cells with a clearance error or a short, by KiCad"""
    b = '%s/%s.kicad_pcb' % (t, name); open(b, 'w').write(text)
    subprocess.run([cli, 'pcb', 'drc', '--severity-all', '--format', 'json', '-o', b + '.json', b], capture_output=True)
    v = json.load(open(b + '.json'))['violations']; bad = {}
    for x in v:
        if x['type'] in ('clearance', 'shorting_items', 'tracks_crossing', 'hole_clearance'):
            p = x['items'][0]['pos']; m = re.search(r'actual ([\d.]+)', x['description']); i = int(p['x'] // CW + COLS * (p['y'] // CH))
            bad[i] = min(bad.get(i, 9), float(m[1]) if m and x['type'] == 'clearance' else 0)
    return bad, Counter(x['type'] for x in v)


def curves(probe, cli, files):
    for f in files:
        d = json.load(open(f)); cases = d['cases']; n = len(cases); shorts = [i for i in range(n) if str(i) not in d['after']]; qs = []; idx = []
        for i, c in enumerate(cases):
            segs = [(tuple(a), tuple(b)) for a, b, m, w, u in (d['after'].get(str(i)) or [x for x in d['after']['b%d' % i] if x[4][:8] not in (uid(i, 0)[:8],)])]
            at = tuple(round(v * 1e6) for v in place(i, c['pts'][0])); path = []
            while segs:
                s = next(s for s in segs if at in s); segs.remove(s); b = s[1] if s[0] == at else s[0]
                path.append({'a': {'x': at[0], 'y': at[1]}, 'b': {'x': b[0], 'y': b[1]}, 'trace': {'net': 0, 'width': 250000, 'layers': 1}}); at = b
            qs.append(json.dumps({'net': 'n%d' % i, 'shove': True, 'curves': True, 'copper': 200000, 'margin': 4000000, 'budget': 512, 'edge': 200000, 'hole': 200000, 'path': path, 'ids': ['IDS']}))
        text = board([dict(c, pts=[], extra=c['extra'] + ['(segment (start %0.5,0.5%) (end %1.5,0.5%) (width 0.25) (layer "F.Cu") (net NET) (uuid "UUID"))']) for c in cases])
        with tempfile.TemporaryDirectory() as t:
            open(t + '/b.kicad_pcb', 'w').write(text); json.dump(qs, open(t + '/q.json', 'w'))
            r = subprocess.run([probe, 'push', t + '/b.kicad_pcb', t + '/q.json'], capture_output=True, text=True)
            if r.returncode: print('exit', r.returncode, r.stderr[-300:]); continue
            ours, kinds = drc(cli, r.stdout, t, 'o')
            theirs, _ = drc(cli, board([dict(c, pts=[], extra=[e for e in c['extra'] if e.startswith('(via')] + [item(x, i, 'NET') for x in d['after'].get(str(i), [])] + [item(x, i, 'OTHER') for x in d['after']['b%d' % i]]) for i, c in enumerate(cases)]), t, 'k')
        how = dict((int(l.split()[0]), l.split(maxsplit=1)[1]) for l in r.stderr.splitlines()); seen = Counter()
        for i, c in enumerate(cases):
            k = 'moved' if not any(x[2] for x in d['after']['b%d' % i]) else 'left'; o = how.get(i, '?')
            mine = 'refused' if 'refused' in o else 'left' if o == 'reshaped 0 replaced 0' else 'another radius' if 'replaced 0' in o else 'straight'
            k = 'shorted' if i in shorts else k + (', too close' if i in theirs else '')
            seen['KiCad: %s | ours: %s%s' % (k, mine, ', too close' if i in ours else '')] += 1
            if mine == 'refused' or i in ours: print('  ', i, c['name'], 'to', c['to'], '|', k, theirs.get(i, ''), '|', mine, ours.get(i, ''))
        print(f, n, 'cases; DRC on ours', dict(kinds))
        for k, v in sorted(seen.items()): print('  %4d %s' % (v, k))


if __name__ == '__main__':
    what, *a = sys.argv[1:] or ['']
    if what == 'record' and len(a) > 3:
        n = int(a[2]) if a[2].isdigit() else -1
        cases = json.load(open(a[2])) if n < 0 else (make if n < 100 else odd if n < 200 else blocked if n < 300 else corners if n < 400 else walled if n < 500 else bent if n < 700 else rounded if n < 800 else crowded if n < 900 else joined if n < 1000 or n >= 1300 else landing)(n)
        if a[4:] and a[4] == '1' or 'drag' in cases[0]: cases = [stepped(c) for c in cases]
        text = run(os.path.abspath(a[0]), os.path.abspath(a[1]), cases, {'mode': int(a[4]) if len(a) > 4 else 2}, int(a[5]) if len(a) > 5 else 77)
        json.dump({'cases': cases, 'after': tracks(text), 'mode': int(a[4]) if len(a) > 4 else 2, 'tracks': tracks(text, True), 'vias': vias(text), 'layers': layers(text), 'barrels': barrels(text)}, open(a[3], 'w'))
    elif what == 'drags' and len(a) > 1: drags(a[0], a[1:])
    elif what == 'shoves' and len(a) > 1: shoves(a[0], a[1:])
    elif what == 'curves' and len(a) > 2: curves(a[0], a[1], a[2:])
    else: raise SystemExit(__doc__)
