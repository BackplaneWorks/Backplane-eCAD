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
in those of the other nets instead, from 1300 on a track dragged onto such (for `shoves` in every MODE),
from 1400 on tracks of all these kinds taken by a corner or an end (for `shoves` in every MODE),
from 1500 on several side by side at once, from 1550 on right onto other copper,
from 1800 on onto drawn shapes on Edge.Cuts, Margin and copper,
from 1900 on onto places where tracks of another net fork, change their width or are locked. MODE is KiCad's: 0 marks, 1 shoves, 2 walks around.
A case is {pts: [[x,y]..], seg: i, to: [x,y], extra: [KiCad text with %X,Y% points]}, in mm inside a cell of 12 x 10.
For MODE 1 the places the mouse went through are saved as way, as the result depends on them.
record needs Xvfb, libX11 and libXtst (for a KiCad in a folder of its own also LD_LIBRARY_PATH and KICAD_STOCK_DATA_HOME) and writes in DIR only, which must not exist: a new KiCad with its own settings and
home, never the one that runs. 70 cases take about a minute; use another SCREEN for each run beside it.
"""
import ctypes as C, json, math, os, random, re, signal, struct, subprocess, sys, tempfile, time, zlib
from collections import Counter

W, H = 1920, 1200
KEYS = {'esc': 0xff1b, 'enter': 0xff0d, 'ctrl': 0xffe3, 'shift': 0xffe1, 'alt': 0xffe9, 'home': 0xff50, 'end': 0xff57, 'f9': 0xffc6}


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

    def click(self, n=1, held=None):
        c = held and self.x.XKeysymToKeycode(self.d, C.c_ulong(KEYS[held]))
        if c: self.t.XTestFakeKeyEvent(self.d, c, 1, C.c_ulong(0)); self.sync()
        self.button(1, n); self.button(0, n)
        if c: self.t.XTestFakeKeyEvent(self.d, c, 0, C.c_ulong(0)); self.sync()

    def box(self, a, b):
        """a selection rectangle: with shift it starts on top of copper too"""
        c = self.x.XKeysymToKeycode(self.d, C.c_ulong(KEYS['shift'])); mid = [(p + q) / 2 for p, q in zip(a, b)]
        self.move(*a, wait=0.05); self.t.XTestFakeKeyEvent(self.d, c, 1, C.c_ulong(0)); self.sync(); self.button(1)
        for p in (mid, b, b): self.move(*p, wait=0.05)
        self.button(0); self.t.XTestFakeKeyEvent(self.d, c, 0, C.c_ulong(0)); self.sync()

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
    # KiCad reads the folder of its own version only.
    for version in ('10.99', '11.0'): config_in(d + '/config/' + version, router, grid)


def config_in(c, router, grid):
    os.makedirs(c, exist_ok=True)
    json.dump({'do_not_show_again': {k: True for k in ('zone_fill_warning', 'env_var_overwrite_warning', 'scaled_3d_models_warning',
               'data_collection_prompt', 'update_check_prompt', 'migrate_wrl_prompt')}, 'system': {'local_history_debounce': 0},
               'graphics': {'canvas_type': 2}, 'input': {'warp_mouse_on_move': False, 'center_on_zoom': False}, 'api': {'enable_server': False}},
              open(c + '/kicad_common.json', 'w'))
    json.dump({'window': {'grid': {'last_size_idx': 0, 'sizes': [{'name': '', 'x': grid, 'y': grid}], 'show': False}},
               'editing': {'magnetic_graphics': False, 'magnetic_pads': 0, 'magnetic_tracks': 0}, 'magnetic_items': {}, 'tools': {'pns': router}},
              open(c + '/pcbnew.json', 'w'))
    json.dump({}, open(c + '/kicad.json', 'w'))
    # Spread Tracks has no key of its own. For live_spread.py.
    open(c + '/user.hotkeys', 'w').write('pcbnew.InteractiveRouter.SpreadTracks\tF9\n')
    # Without tables of libraries KiCad 11 starts with its setup wizard.
    for t in ('fp', 'sym', 'design_block'): open('%s/%s-lib-table' % (c, t.replace('_', '-')), 'w').write('(%s_lib_table\n  (version 7)\n)\n' % t)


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


def held(c, up=(0, 0), grid=0.5):
    """where KiCad takes hold for the mouse at `grab`: PCB_GRID_HELPER::AlignToSegment. `up` rounds a mouse between two places of the grid."""
    m = start_of(c); a, b = c['pts'][c['seg']:c['seg'] + 2]
    if 'drag' in c: a, b = [[float(v) for v in t.split(',')] for t in re.findall(r'%([-\d.]+,[-\d.]+)%', c['extra'][c['drag']])]
    near = min((a, b), key=lambda p: math.dist(p, m))
    if math.dist(near, m) < c.get('w', 0.25) / 2: return near
    to = [(math.floor(v / grid + 0.5 + 1e-7) if u else math.ceil(v / grid - 0.5 - 1e-7)) * grid for v, u in zip(m, up)]; best = math.dist(near, m); u = (b[0] - a[0], b[1] - a[1])
    for d in ((1, 0), (0, 1), (1, 1), (1, -1)):
        k = u[0] * d[1] - u[1] * d[0]
        if abs(k) < 1e-9: continue
        t = ((to[0] - a[0]) * d[1] - (to[1] - a[1]) * d[0]) / k; q = [a[0] + u[0] * t, a[1] + u[1] * t]
        if -2e-6 <= t <= 1 + 2e-6 and math.dist(q, to) < best - 1e-9: best = math.dist(q, to); near = q
    return near


def board(cases):
    o = ['(kicad_pcb (version 20250216) (generator "pcbnew") (generator_version "9.99") (general (thickness 1.6)) (paper "A2")',
         '(layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user)) (setup) (net 0 "")']
    # Four copper layers where a case has something on an inner one.
    if any('"In' in t for c in cases for t in c.get('extra', [])): o[1] = o[1].replace('(2 "B.Cu" signal)', '(4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal)')
    if any('"Margin"' in t for c in cases for t in c.get('extra', [])): o[1] = o[1].replace('(25 "Edge.Cuts" user)', '(25 "Edge.Cuts" user) (27 "Margin" user)')
    # The two nets of a pair have one name but for the ending. The first letter keeps which is which, see `plain`.
    o += ['(net %d "%s")' % (i + 1, 'n%d' % i if 'pair' not in c else '%s%d_%s' % (('x', i, 'P') if c['pair'] else ('y', i, 'N'))) for i, c in enumerate(cases)]
    o += ['(net %d "%s")' % (len(cases) + i + 1, 'b%d' % i if 'pair' not in c else '%s%d_%s' % (('x', i, 'N') if c['pair'] else ('y', i, 'P'))) for i, c in enumerate(cases)]
    o.append('(gr_rect (start -1 -1) (end %d %d) (stroke (width 0.1) (type solid)) (fill no) (layer "Edge.Cuts") (uuid "%s"))' % (COLS * CW + 1, ROWS * CH + 1, uid(9999, 0)))
    for i, c in enumerate(cases):
        for k, (a, b) in enumerate(zip(c['pts'], c['pts'][1:])):
            a, b = place(i, a), place(i, b)
            if str(k) in c.get('mid', {}): o.append('(arc (start %.6f %.6f) (mid %.6f %.6f) (end %.6f %.6f) (width %g) (layer "F.Cu") (net %d) (uuid "%s"))' % (*a, *place(i, c['mid'][str(k)]), *b, c.get('w', 0.25), i + 1, uid(i, k))); continue
            if k in c.get('flip', []): a, b = b, a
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
    if x1 - x0 > 1250 and y1 - y0 > 900:
        # With open shapes on Edge.Cuts there is no board to paint: the two long sides of its frame.
        # The frame of the sheet runs on out of the window.
        far = []
        for y in range(105, H - 65):
            x = 345
            while x < 1645:
                if inside(y, x): x += 1; continue
                z = x
                while z < 1650 and not inside(y, z): z += 1
                if 600 < z - x and z < 1645: far.append((y, x, z - 1))
                x = z
        y0, y1, x0, x1 = far[0][0] + 1, far[-1][0] - 1, far[0][1] + 1, far[0][2] - 1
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
                # Several at once are selected first.
                for j, q in enumerate(c.get('pick', [])): s.move(*at(place(i, q)), wait=0.05); settled(p); s.click(held='shift' if j else None); time.sleep(0.35); settled(p)
                # All vias at one place: what lies whole in a box from left to right.
                if 'box' in c: s.box(*(at((m[0] + x, m[1] + y)) for x, y in (c['box'][:2], c['box'][2:]))); time.sleep(0.35); settled(p)
                if 'box' in c and i == 0: s.png(d + '/box.png')
                if 'spread' in c:
                    # It asks for the track to spread around in a message over the canvas, which goes away with the click on that.
                    s.key('f9', wait=0.3); settled(p); now = bar()
                    if now not in spots: spots[now] = find(s)
                    ox, oy, k = spots[now]; s.move(*(v + 4 for v in at(m)), wait=0.05); s.move(*at(m), wait=0.05); settled(p); s.click(); time.sleep(0.3); settled(p); now = bar()
                    if now not in spots: spots[now] = find(s)
                    ox, oy, k = spots[now]; break
                s.move(*at(m), wait=0.05); settled(p); s.key('d', wait=0.05); settled(p)
                if bar() == now: break
            way = [place(i, q) for q in c['way']] if 'way' in c else [(m[0] + (e[0] - m[0]) * t, m[1] + (e[1] - m[1]) * t) for t in (0.3, 0.7, 1, 1)]
            for q in way: s.move(*at(q), wait=0.03); settled(p)
            s.click() if go else s.key('esc')
            time.sleep(0.05); settled(p)
            # A click where several tracks are blocked does not end their drag.
            if go and ('pick' in c or 'box' in c): s.key('esc'); settled(p)
            # KiCad keeps the router's index from one drag to the next, and what an earlier case did to it decides which obstacle
            # comes first. After an undo and a redo it is built anew, as after opening the board.
            if go: s.key('ctrl', 'z'); settled(p); s.key('ctrl', 'y'); settled(p)
        s.move(900, 700); s.key('esc'); s.png(d + '/end.png')
        s.key('ctrl', 's', wait=1)
        for _ in range(160):
            if os.stat(f).st_mtime_ns != before: break
            time.sleep(0.25)
        else: raise SystemExit('not saved, see %s/end.png and kicad.log' % d)
        time.sleep(0.5)
    finally: stop(p); s.close()
    return open(f).read()


def plain(text):
    """the nets of pairs with the names the others have"""
    return re.sub(r'\b([xy])(\d+)_([PN])\b', lambda m: ('n' if (m[1] == 'x') == (m[3] == 'P') else 'b') + m[2], text)


def tracks(text, whole_name=False):
    """{net: sorted [(x1 y1 x2 y2 width uuid)]} in nm"""
    out = {}; text = plain(text)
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
    return {m[2]: ' '.join(re.search(r'\(%s ([^)]*)\)' % k, re.sub(r'\(backdrill\s*\(size[^)]*\)\s*\(layers[^)]*\)\s*\)', '', m[1]))[1] for k in ('size', 'drill', 'layers')) for m in re.finditer(r'\(via\s(.*?)\(uuid "([^"]*)"\)', text, re.S)}


def vias(text):
    """sorted [(x y net uuid)] in nm"""
    out = []; text = plain(text)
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


def drawn(seed):
    """dragged right onto a drawn shape: a line, arc, circle, box, box with round corners or polygon, hollow or filled"""
    r = random.Random(seed); out = []; kinds = ['line', 'arc', 'arc', 'arc', 'circle', 'rect', 'rect', 'round', 'poly', 'poly']; deg = math.pi / 180
    for c in make(seed + 14000, 4000):
        if len(out) == 70: break
        kind = kinds[len(out) % len(kinds)]; layer = ('Edge.Cuts', 'Margin', 'F.Cu')[len(out) // len(kinds) % 3]
        for _ in range(60):
            x, y = (v + r.uniform(-0.6, 0.6) for v in c['to']); w = r.choice([0.05, 0.3]); fill = kind in ('circle', 'rect', 'round', 'poly') and r.random() < 0.5
            if fill and layer == 'F.Cu' and r.random() < 0.3: w = 0
            a = r.uniform(0, 360); R = r.uniform(0.3, 1.2); on = lambda t, q=1: (x + q * R * math.cos(t * deg), y + q * R * math.sin(t * deg)); at = '%%%.6f,%.6f%%'
            if kind == 'line': p = [on(a), on(a + 180)]; t = '(gr_line (start %s) (end %s)' % tuple(at % v for v in p)
            elif kind == 'arc': b = r.choice([90, 90, r.uniform(30, 170), r.uniform(190, 320)]); p = [on(a + b * k / 16) for k in range(17)]; t = '(gr_arc (start %s) (mid %s) (end %s)' % tuple(at % p[k] for k in (0, 8, 16))
            elif kind == 'circle': R *= 0.7; p = [on(k * 15) for k in range(24)]; t = '(gr_circle (center %s) (end %s)' % (at % (x, y), at % on(0))
            elif kind == 'poly': q = [on(a + k * 60 + r.uniform(-20, 20), r.uniform(0.6, 1)) for k in range(6)][::r.choice([1, 2])]; p = q; t = '(gr_poly (pts %s)' % ' '.join('(xy %s)' % at % v for v in q)
            else: u, v = r.uniform(0.3, 1), r.uniform(0.3, 1); p = [(x - u, y - v), (x + u, y - v), (x + u, y + v), (x - u, y + v)]; t = '(gr_rect (start %s) (end %s)' % (at % p[0], at % p[2])
            p = p + p[:1] if kind != 'arc' else p
            if not all(0.8 <= v[0] <= 11.2 and 0.8 <= v[1] <= 9.2 for v in p): continue
            if min(gap(u, v, *q) for u, v in zip(p, p[1:]) for q in zip(c['pts'], c['pts'][1:])) < 1.0: continue
            if any(kind != 'arc' and hit_inside(p, q) for q in c['pts']): continue
            t += ' (stroke (width %g) (type solid))' % w + (' (fill %s)' % ('yes' if fill else 'no') if kind not in ('line', 'arc') else '') + (' (radius %.3f)' % (r.uniform(0.1, 0.9) * min(u, v)) if kind == 'round' else '')
            c['extra'] = [t + ' (layer "%s") (uuid "UUID"))' % layer]; c['name'] = '%s %s %g%s' % (kind, layer, w, ' filled' if fill else ''); out.append(c); break
    return out


def hit_inside(ring, p):
    n = 0
    for a, b in zip(ring, ring[1:]):
        if (a[1] > p[1]) != (b[1] > p[1]) and p[0] < a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]): n += 1
    return n % 2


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


def forked(seed):
    """dragged onto places where KiCad has a virtual via: three or four tracks of a net meet, their width changes, or one is locked"""
    D = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)]; r = random.Random(seed); out = []
    for c in make(seed + 9000, 3000):
        if len(out) == 70: break
        own = [(a, b, 0.25) for a, b in zip(c['pts'], c['pts'][1:])]; obs = []; copper = []
        for net in ('OTHER', 'THIRD')[:r.randint(1, 2)]:
            for _ in range(40):
                at = tuple(round(v + r.uniform(-0.9, 0.9), 3) for v in c['to']); kind = r.choice(['fork', 'fork', 'width', 'locked']); arms = []; h0 = r.randrange(8)
                turns = [0, r.choice([3, 4, 5])] if kind != 'fork' else r.choice([[0, 2, 4], [0, 3, 5], [0, 2, 5], [0, 4, 6], [0, 2, 4, 6]])
                for k, t in enumerate(turns):
                    p, h, w = at, (h0 + t) % 8, [0.25, 0.4][k == 1 and kind == 'width']
                    for _ in range(r.randint(1, 2)):
                        l = r.randint(2, 5) * 0.4; q = (round(p[0] + D[h][0] * l, 3), round(p[1] + D[h][1] * l, 3))
                        arms.append((p, q, w, kind == 'locked' and k == 1 and p == at)); p = q; h = (h + r.choice([-1, 1])) % 8
                if not all(1 <= v[0] <= 11 and 1 <= v[1] <= 9 for a in arms for v in a[:2]): continue
                if any(gap(*a[:2], *b[:2]) < (a[2] + b[2]) / 2 + 0.21 for a in arms for b in own + copper): continue
                copper += arms
                for p, q, w, fixed in arms: obs.append('(segment (start %%%.3f,%.3f%%) (end %%%.3f,%.3f%%) (width %g)%s (layer "F.Cu") (net %s) (uuid "UUID"))' % (*p, *q, w, ' (locked yes)' if fixed else '', net))
                break
        if obs: c['extra'] += obs; out.append(c)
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


def ended(seed):
    """the other kinds, taken by a corner or a loose end instead; which way round a track was drawn is by chance"""
    r = random.Random(seed); k = seed % 100; out = []
    for c in [make, odd, blocked, walled, crowded, joined, bent, rounded][k % 8](k + [0, 100, 200, 400, 800, 900, 500, 700][k % 8]):
        p, mid = c['pts'], c.get('mid', {}); at = r.choice([0, len(p) - 1, r.randrange(len(p))]); segs = [i for i in (at - 1, at) if 0 <= i < len(p) - 1 and str(i) not in mid]
        if not segs or math.dist(p[at], c['to']) < 0.6: continue
        # A via at the end would be dragged itself.
        if at in (0, len(p) - 1): c['extra'] = [t for t in c['extra'] if '(net NET)' not in t]
        # The mouse has to find the end within half the width.
        if c.get('w', 1) < 0.25: c['w'] = 0.25
        out.append(dict(c, grab=p[at], seg=r.choice(segs), flip=[i for i in range(len(p) - 1) if r.random() < 0.5]))
    return out


def bus(seed, n=70):
    """two to four tracks side by side, of nets of their own, selected and dragged together; from 1550 on right onto other copper"""
    r = random.Random(seed); out = []; NETS = ['OTHER', 'THIRD', 'FOURTH']
    for c in make(seed + 11000, 1500):
        if len(out) == n: break
        p, i = c['pts'], c['seg']; k = len(p) - 1; lanes = [p]; gap_ = r.choice([0.5, 0.6, 0.75])
        dirs = [[(b[j] - a[j]) / math.dist(a, b) for j in (0, 1)] for a, b in zip(p, p[1:])]
        if any(dirs[j][0] * dirs[j + 1][0] + dirs[j][1] * dirs[j + 1][1] < 0.5 for j in range(k - 1)): continue
        for l in range(1, r.randint(2, 4)):
            off = l * gap_; q = []
            for j in range(k + 1):
                u, v = dirs[max(j - 1, 0)], dirs[min(j, k - 1)]; nx, ny = -u[1] - v[1], u[0] + v[0]; h = math.hypot(nx, ny); cos = h / 2
                q.append([round(p[j][0] + nx / h * off / cos, 6), round(p[j][1] + ny / h * off / cos, 6)])
            lanes.append(q)
        flat = [v for q in lanes for v in q]
        if not all(1 <= v[0] <= 11 and 1 <= v[1] <= 9 for v in flat) or any(math.dist(a, b) < 0.8 for q in lanes for a, b in [q[i:i + 2]]): continue
        segs = [(a, b) for q in lanes for a, b in zip(q, q[1:])]
        if any(gap(*x, *y) < 0.45 for g, a in enumerate(lanes) for b in lanes[g + 1:] for x in zip(a, a[1:]) for y in zip(b, b[1:])): continue
        extra = []; also = []; pick = []
        for l, q in enumerate(lanes):
            pick.append([(q[i][j] + q[i + 1][j]) / 2 for j in (0, 1)])
            if not l: continue
            for j, (a, b) in enumerate(zip(q, q[1:])):
                if j == i: also.append(len(extra))
                extra.append('(segment (start %%%.6f,%.6f%%) (end %%%.6f,%.6f%%) (width 0.25) (layer "F.Cu") (net %s) (uuid "UUID"))' % (*a, *b, NETS[l - 1]))
        if seed >= 1550:
            x, y = c['to']
            for t in range(60):
                a = (round(x + r.uniform(-1.5, 1.5), 3), round(y + r.uniform(-1.5, 1.5), 3)); b = (round(a[0] + r.choice([0, 0.8]), 3), a[1])
                if not all(1 <= v[0] <= 11 and 1 <= v[1] <= 9 for v in (a, b)) or min(gap(a, b, *x) for x in segs) < 0.75: continue
                extra.append('(via (at %%%.3f,%.3f%%) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net 0) (uuid "UUID"))' % a if a == b else
                             '(segment (start %%%.3f,%.3f%%) (end %%%.3f,%.3f%%) (width 0.25) (layer "F.Cu") (net 0) (uuid "UUID"))' % (*a, *b)); break
            else: continue
        out.append(dict(c, extra=extra, also=also, pick=pick, grab=pick[0]))
    return out


def twin(seed, n=70):
    """a differential pair, one track of it dragged; from 1750 on right onto other copper"""
    r = random.Random(seed); out = []
    for c in make(seed + 21000, 3000):
        if len(out) == n: break
        p, i = c['pts'], c['seg']; k = len(p) - 1; off = 0.25 + r.choice([0.2, 0.2, 0.2, 0.25, 0.25, 0.4]); side = r.choice([-1, 1]); q = []
        dirs = [[(b[j] - a[j]) / math.dist(a, b) for j in (0, 1)] for a, b in zip(p, p[1:])]
        if any(dirs[j][0] * dirs[j + 1][0] + dirs[j][1] * dirs[j + 1][1] < 0.5 for j in range(k - 1)): continue
        for j in range(k + 1):
            u, v = dirs[max(j - 1, 0)], dirs[min(j, k - 1)]; nx, ny = -u[1] - v[1], u[0] + v[0]; h = math.hypot(nx, ny); cos = h / 2
            q.append([round(p[j][t] + (nx, ny)[t] / h * side * off / cos, 6) for t in (0, 1)])
        if any(math.dist(a, b) < 0.8 for a, b in zip(q, q[1:])): continue
        # The other half spreads out at an end.
        for e in (0, -1):
            if r.random() < 0.35:
                d = dirs[e]; w = 1 if e else -1; a = math.atan2(d[1] * w, d[0] * w) + math.radians(45) * side * w; far = r.choice([0.5, 1]) * math.sqrt(2)
                z = [round(q[e][0] + math.cos(a) * far, 6), round(q[e][1] + math.sin(a) * far, 6)]; q = q + [z] if e else [z] + q
        def cut(way, keep):
            """some legs in two or three pieces on one straight line"""
            o = []
            for j, (a, b) in enumerate(zip(way, way[1:])):
                t = [] if r.random() < 0.6 else sorted(r.sample([0.25, 0.4, 0.6, 0.75], r.choice([1, 2])))
                o += [a] + [[round(a[x] + (b[x] - a[x]) * v, 6) for x in (0, 1)] for v in t]
                if j == keep: at = len(o) - 1 - r.randrange(len(t) + 1)
            return o + [way[-1]], at
        p2, seg = cut(p, i); q2, _ = cut(q, 0)
        flat = p2 + q2
        if not all(1 <= v[0] <= 11 and 1 <= v[1] <= 9 for v in flat): continue
        if min(gap(*x, *y) for x in zip(p, p[1:]) for y in zip(q, q[1:])) < 0.44 or crosses(q): continue
        extra = []; back = r.random() < 0.5
        for a, b in zip(q2, q2[1:]):
            if back: a, b = b, a
            extra.append('(segment (start %%%.6f,%.6f%%) (end %%%.6f,%.6f%%) (width 0.25) (layer "F.Cu") (net OTHER) (uuid "UUID"))' % (*a, *b))
        own = len(extra); m = [(p2[seg][t] + p2[seg + 1][t]) / 2 for t in (0, 1)]; segs = [*zip(p, p[1:]), *zip(q, q[1:])]
        c = dict(c, pts=p2, seg=seg, grab=m, extra=extra, pair=r.random() < 0.5, flip=list(range(len(p2) - 1)) if r.random() < 0.5 else [])
        # Now and then it is the other half that is taken, where it may run alone.
        if r.random() < 0.3: c['drag'] = r.randrange(own); a, b = q2[c['drag']:c['drag'] + 2]; c['grab'] = [round((a[t] + b[t]) / 2, 6) for t in (0, 1)]
        if seed >= 1750:
            x, y = c['to']
            for t in range(60):
                a = (round(x + r.uniform(-1.5, 1.5), 3), round(y + r.uniform(-1.5, 1.5), 3)); b = (round(a[0] + r.choice([0, 0.8]), 3), a[1])
                if not all(1 <= v[0] <= 11 and 1 <= v[1] <= 9 for v in (a, b)) or min(gap(a, b, *x) for x in segs) < 0.75: continue
                extra.append('(via (at %%%.3f,%.3f%%) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net 0) (uuid "UUID"))' % a if a == b else
                             '(segment (start %%%.3f,%.3f%%) (end %%%.3f,%.3f%%) (width 0.25) (layer "F.Cu") (net 0) (uuid "UUID"))' % (*a, *b)); break
            else: continue
        out.append(c)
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
                    if w[0] == '+': n = list(map(int, w[1:6])); mine.append((*sorted([(n[0], n[1]), (n[2], n[3])]), (), n[4], ''))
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
        # Where the way on is blocked KiCad stays at the last place that worked. Backplane's KiCad, and ours, halve the way back to it
        # and so get nearer: there ours is asked for the way without its last places.
        # As in `drags`: halfway places of the grid either way, and places KiCad passed over; the first is the way as recorded.
        with tempfile.TemporaryDirectory() as t:
            open(t + '/b.kicad_pcb', 'w').write(text); runs = []; stay = []
            # KiCad starts with a drag to the place of the grab. Without the places kept (`way`) ties of the grid could go either way.
            for down, stops in [(0, None), (1, None)] + ([(2, None)] if 'grab' in cases[0] else []) + ([(u, None) for u in ((0, 1), (1, 0), (1, 1))] if 'pair' in cases[0] else []) + [(d, s) for s in ((0.3, 0.7, 1), (0.3, 1), (0.7, 1), (1,), (0.3, 1, 1), (0.7, 1, 1), (1, 1)) for d in (0, 1)] + [(d, s) for s in (-2, -3, (0.3, 0.7), (0.3,)) for d in (0, 1)]:
                stay.append(isinstance(stops, int) or stops is not None and stops[-1] != 1); mv = []
                for i, c in enumerate(cases):
                    m = start_of(c) if 'pair' not in c else held(c, down) if isinstance(down, tuple) else held(c); nm = lambda p: [round(1e6 * v) for v in place(i, p)]
                    grid = lambda p: nm([(math.ceil(2 * v - 0.5 - 1e-9) if down == 1 else math.floor(2 * v + 0.5 + 1e-9)) / 2 for v in p])
                    # The lines straight from the place of the grab are part of KiCad's grid.
                    if down == 2: grid = lambda p: nm([m[k] if abs(v - m[k]) < 0.25 else v for k, v in enumerate(p)])
                    way = [grid(p) for p in c['way']][:stops] if 'way' in c and isinstance(stops, (int, type(None))) else [grid([m[k] + (c['to'][k] - m[k]) * s for k in (0, 1)]) for s in ((0.3, 0.7, 1, 1)[:stops] if isinstance(stops, int) else stops or (0.3, 0.7, 1))]
                    mv.append({'seed': uid(i, 100 + c['drag'] if 'drag' in c else c['seg']), 'x': 0, 'y': 0, 'shove': d['mode'] == 1, 'also': [uid(i, 100 + k) for k in c.get('also', [])], 'mouse': [nm(m)] + way})
                json.dump(mv, open(t + '/m.json', 'w')); r = subprocess.run([probe, t + '/b.kicad_pcb', t + '/m.json'], capture_output=True, text=True)
                if r.returncode: print(f, 'exit', r.returncode, r.stderr[-500:]); return
                rows = {}
                for l in plain(r.stdout).splitlines(): k, *w = l.split(); rows.setdefault(int(k), []).append(w)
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
            seen[how, 'same' if hit == 0 else 'same with halves of the grid the other way' if hit == 1 else 'same, KiCad stayed at an earlier place' if hit is not None and stay[hit] else 'same by the way of the mouse' if hit is not None else 'ours refused' if runs[0][i][1] == 'same' else 'different'] += 1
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
        cases = json.load(open(a[2])) if n < 0 else (make if n < 100 else odd if n < 200 else blocked if n < 300 else corners if n < 400 else walled if n < 500 else bent if n < 700 else rounded if n < 800 else crowded if n < 900 else joined if n < 1000 or 1300 <= n < 1400 else forked if n >= 1900 else drawn if n >= 1800 else twin if n >= 1700 else bus if n >= 1500 else ended if n >= 1400 else landing)(n)
        if a[4:] and a[4] == '1' or 'drag' in cases[0] or 'grab' in cases[0]: cases = [stepped(c) for c in cases]
        text = run(os.path.abspath(a[0]), os.path.abspath(a[1]), cases, {'mode': int(a[4]) if len(a) > 4 else 2}, int(a[5]) if len(a) > 5 else 77)
        json.dump({'cases': cases, 'after': tracks(text), 'mode': int(a[4]) if len(a) > 4 else 2, 'tracks': tracks(text, True), 'vias': vias(text), 'layers': layers(text), 'barrels': barrels(text)}, open(a[3], 'w'))
    elif what == 'drags' and len(a) > 1: drags(a[0], a[1:])
    elif what == 'shoves' and len(a) > 1: shoves(a[0], a[1:])
    elif what == 'curves' and len(a) > 2: curves(a[0], a[1], a[2:])
    else: raise SystemExit(__doc__)
