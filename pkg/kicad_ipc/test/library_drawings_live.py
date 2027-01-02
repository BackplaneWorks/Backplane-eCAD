"""library_drawings_live.py PACKAGE KICAD [kinds] [-v]: 600 footprints with a dimension, barcode, table or picture on both sides of a
board and at several angles, in an older and in the newest board format, saved to a library by KiCad's own server and by ours, read
back by KiCad and compared child by child. KICAD is a KiCad 17.5 folder; `kinds` is a list like "dim,img rot". Needs Pillow."""
import os, re, sys, subprocess, tempfile, time, base64, struct, zlib, collections
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from kipc import Client, ld, one, fields, varint
V = "-v" in sys.argv; a = [x for x in sys.argv[1:] if x != "-v"]; pkg, kic = map(os.path.abspath, a[:2]); only = a[2].split(",") if len(a) > 2 else None
num = lambda i, v: varint(i << 3) + varint(v); cnt = [0]
def uid(): cnt[0] += 1; return f'(uuid "00000000-0000-4000-8000-{cnt[0]:012d}")'
def png(w, h):
    raw = b"".join(b"\0" + bytes(((x * 20) % 256, (y * 30) % 256, (x * y) % 256)[c] for x in range(w) for c in range(3)) for y in range(h)); ch = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    return base64.b64encode(b"\x89PNG\r\n\x1a\n" + ch(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + ch(b"IDAT", zlib.compress(raw)) + ch(b"IEND", b"")).decode()
E = lambda j="", t=0.15: f'(effects (font (size 1 1.1) (thickness {t})){" (justify " + j + ")" if j else ""})'
L = lambda s, n: f'(layer "{n.replace("X.", s + ".")}")'
def dim(ty, lay, s, mode=0, keep="", j="", ang=0, over="", sz="", orient=0, x2=4, y2=1, arrow="outward", unl="", h=1.5):
    al = ty in ("aligned", "orthogonal")
    txt = "" if ty == "center" else f'(gr_text "4.1231" (at 2 -1.7 {ang}) {L(s, lay)} {uid()} {E(j)})'
    f = "" if ty == "center" else f'(format (prefix "p") (suffix "s") (units 3) (units_format 1) (precision 4) {over} {sz})'
    return (f'(dimension (type {ty}) {L(s, lay)} {uid()} (pts (xy 0.5 0.3) (xy {x2} {y2})) ' + (f"(height {h}) " if al else "") + ("(leader_length 1.2) " if ty == "radial" else "") + (f"(orientation {orient}) " if ty == "orthogonal" else "") + f
      + f'(style (thickness 0.1) (arrow_length 1.27) (text_position_mode {mode}) ' + (f"(arrow_direction {arrow}) " if al else "") + ("(extension_height 0.58642) " if al else "") + ("(text_frame 1) " if ty == "leader" else "") + f'(extension_offset 0.5) {keep}) ' + txt + ")")
def bar(ty, lay, s, ang, more="", hide="(hide no)"): return f'(barcode (at 1.5 -2.25 {ang}) {L(s, lay)} (size 6 3) (text "AB12") (text_height 1.5) (type {ty}) {"(ecc_level M)" if "qr" in ty else ""} {hide} (knockout no) {more} {uid()})'
def table(lay, s, ang=0, j="", span=False):
    W, H = [3, 5, 4], [2, 3]; cells = ""; import math
    for r in range(2):
        for c in range(3):
            x, y = sum(W[:c]), sum(H[:r]); sp = ("2 1" if (r, c) == (0, 0) else "0 0" if (r, c) == (0, 1) else "1 1") if span else "1 1"; x2 = x + W[c] + (W[1] if sp == "2 1" else 0)
            cells += f'(table_cell "r{r}c{c}" (start {x} {y}) (end {x2} {y + H[r]}) (margins 0.5 0.6 0.7 0.8) (span {sp}) {f"(angle {ang})" if ang else ""} {L(s, lay)} {uid()} {E(j)})'
    return f'(table (column_count 3) {uid()} {L(s, lay)} (border (external yes) (header yes) (stroke (width 0.1) (type solid))) (separators (rows yes) (cols yes) (stroke (width 0.1) (type solid))) (column_widths 3 5 4) (row_heights 2 3) (cells {cells}))'
def pic(kind):
    from PIL import Image; import io
    m = Image.new("RGBA", (31, 17)); m.putdata([((x * 8) % 256, (y * 15) % 256, (x * y) % 256, (255 if kind != "alpha" else (x * 9 + y) % 256)) for y in range(17) for x in range(31)]); o = io.BytesIO()
    if kind == "jpg": m.convert("RGB").save(o, "JPEG", quality=92, dpi=(150, 150))
    elif kind == "pal": m.convert("RGB").quantize(16).save(o, "PNG", dpi=(200, 200), transparency=3)
    elif kind == "grey": m.convert("L").save(o, "PNG")
    elif kind == "bmp": m.convert("RGB").save(o, "BMP")
    elif kind == "gif": m.convert("RGB").save(o, "GIF")
    else: m.save(o, "PNG", dpi=(96, 96))
    return base64.b64encode(o.getvalue()).decode()
def img(lay, s, more="", data=None): return f'(image (at 2 -3) {L(s, lay)} {more} (data "{data or png(13, 7)}") {uid()})'
K = collections.OrderedDict()
for lay in ("X.Fab", "X.SilkS", "Dwgs.User"):
    for ty in ("aligned", "orthogonal", "leader", "center", "radial"): K[f"dim {ty} {lay}"] = lambda s, ty=ty, lay=lay: dim(ty, lay, s)
K["dim ortho1"] = lambda s: dim("orthogonal", "X.Fab", s, orient=1)
for m in (1, 2, 3): K[f"dim mode{m}"] = lambda s, m=m: dim("aligned", "X.Fab", s, mode=m)
for an in (30, 90, 200): K[f"dim manual{an}"] = lambda s, an=an: dim("aligned", "X.Fab", s, mode=2, ang=an, j="left top")
K["dim keep"] = lambda s: dim("aligned", "X.Fab", s, keep="(keep_text_aligned yes)"); K["dim keepneg"] = lambda s: dim("aligned", "X.Fab", s, keep="(keep_text_aligned yes)", x2=-3, y2=5, h=-2)
K["dim over"] = lambda s: dim("aligned", "X.Fab", s, over='(override_value "zz")', sz="(suppress_zeroes yes)", arrow="inward"); K["dim mirrored"] = lambda s: dim("aligned", "X.Fab", s, j="mirror")
for ty in ("code39", "code128", "datamatrix", "qr", "microqr"): K[f"bar {ty}"] = lambda s, ty=ty: bar(ty, "X.SilkS", s, 0)
for an in (90, 30, -45): K[f"bar qr{an}"] = lambda s, an=an: bar("qr", "X.SilkS", s, an)
K["bar user"] = lambda s: bar("qr", "Dwgs.User", s, 20, "(margins 1 2)", "(hide yes)"); K["bar cu"] = lambda s: bar("qr", "X.Cu", s, 20)
for lay in ("X.Fab", "Dwgs.User"): K[f"table {lay}"] = lambda s, lay=lay: table(lay, s)
K["table 90"] = lambda s: table("X.Fab", s, 90); K["table left"] = lambda s: table("X.Fab", s, 0, "left top"); K["table span"] = lambda s: table("X.SilkS", s, 0, "right bottom", True)
K["img fab"] = lambda s: img("X.Fab", s); K["img user"] = lambda s: img("Dwgs.User", s, "(scale 2.5)")
for k in ("jpg", "pal", "grey", "alpha", "bmp", "gif"): K[f"img {k}"] = lambda s, d=pic(k): img("X.Fab", s, "", d)
K["img rot30"] = lambda s: img("X.Fab", s, "(scale 1.25)"); K["img rot90"] = lambda s: img("Dwgs.User", s, "(scale 1.5)")
for ty, o in (("orthogonal", 0), ("orthogonal", 1), ("radial", 0), ("leader", 0)): K[f"dim keep {ty}{o}"] = lambda s, ty=ty, o=o: dim(ty, "X.Fab", s, keep="(keep_text_aligned yes)", orient=o, ang=40)
K["dim orthomode1"] = lambda s: dim("orthogonal", "X.Fab", s, mode=1, orient=1, h=-2); K["dim neg"] = lambda s: dim("aligned", "X.SilkS", s, h=-1.5, x2=-3, y2=-2)
K["dim cu"] = lambda s: dim("aligned", "X.Cu", s, x2=0.5, y2=5); K["dim manual ortho"] = lambda s: dim("orthogonal", "X.Fab", s, mode=2, ang=15, j="right"); K["dim inner"] = lambda s: dim("aligned", "Edge.Cuts", s)
if only: K = {k: v for k, v in K.items() if any(k.startswith(o) for o in only)}
A = (0, 90, 30, 180, -120); fps = []; cases = []
for i, (k, f) in enumerate(K.items()):
    for j, an in enumerate(A):
        for s in "FB":
            cnt[0] = 1000 * len(cases) + 5000; u = uid(); cases.append((f"{k} @{an} {s}", u[7:-2]))
            fps.append(f'(footprint "S:P" (layer "{s}.Cu") {u} (at {40 * (i % 12) + 30} {40 * (2 * j + (s == "B")) + 30} {an}) (attr smd) (property "Reference" "U1" (at 0 5 {an}) {L(s, "X.SilkS")} {uid()} {E("mirror" if s == "B" else "")}) (property "Value" "P" (at 0 6 {an}) {L(s, "X.Fab")} {uid()} {E("mirror" if s == "B" else "")}) {f(s)} (pad "1" smd rect (at -1 0 {an}) (size 1 1) (layers "{s}.Cu") {uid()}))')
LY = "".join(f'({n} "{l}" {"signal" if l.endswith(".Cu") else "user"})' for n, l in ((0, "F.Cu"), (2, "B.Cu"), (5, "F.SilkS"), (7, "B.SilkS"), (1, "F.Mask"), (3, "B.Mask"), (13, "F.Paste"), (15, "B.Paste"), (17, "Dwgs.User"), (25, "Edge.Cuts"), (31, "F.CrtYd"), (29, "B.CrtYd"), (35, "F.Fab"), (33, "B.Fab")))
def tree(t):
    st = [[]]
    for m in re.finditer(r'"(?:[^"\\]|\\.)*"|[()]|[^\s()"]+', t):
        w = m.group()
        if w == "(": st.append([])
        elif w == ")": l = st.pop(); st[-1].append(l)
        else:
            try: w = repr(round(float(w), 6) + 0.0)
            except ValueError: pass
            st[-1].append(w)
    return st[0][0]
def body(p):
    t = tree(open(p).read()); t = next((c for c in t if c[0] == "footprint"), t)
    def rid(n): return [rid(c) if isinstance(c, list) else c for c in n if not (isinstance(c, list) and c and c[0] in ("uuid", "generator", "generator_version"))]
    return rid(t)
def diff(x, y, at=""):
    if isinstance(x, str) or isinstance(y, str):
        if x == y: return []
        try:
            if abs(float(x) - float(y)) <= 2.01e-6: return []  # KiCad rounds a turned place twice, to whole nanometres
        except (ValueError, TypeError): pass
        return [(at, x, y)]
    if len(x) != len(y) or [c[0] if isinstance(c, list) and c else c if i == 0 else "" for i, c in enumerate(x)] != [c[0] if isinstance(c, list) and c else c if i == 0 else "" for i, c in enumerate(y)]:
        hx, hy = [[c if isinstance(c, str) else "(" + str(c[0] if c else "") + ")" for c in z] for z in (x, y)]; return [(at, " ".join(hx)[:200], " ".join(hy)[:200])]
    return [d for i, (p, q) in enumerate(zip(x, y)) for d in diff(p, q, at + "/" + (x[0] if x and isinstance(x[0], str) else "") + str(i))]
bad = 0; T0 = time.time()
with tempfile.TemporaryDirectory(prefix="bf", ignore_cleanup_errors=True) as d:
    w = lambda n, t: open(f"{d}/{n}", "w").write(t); w("old.kicad_pcb", f'(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4") (layers {LY}) ' + "\n".join(fps) + ")\n")
    env = dict(os.environ, KICAD_RUNTIME=pkg, XDG_CACHE_HOME=d + "/c", KICAD_CONFIG_HOME=d + "/cfg"); env.pop("KICAD_SHARE", None)
    import shutil; shutil.copy(d + "/old.kicad_pcb", d + "/new.kicad_pcb"); r = subprocess.run([kic + "/bin/kicad-cli", "pcb", "upgrade", "--force", d + "/new.kicad_pcb"], capture_output=True, text=True, env=env)
    print("upgrade", r.returncode, (r.stdout + r.stderr)[-200:].strip(), re.search(r"version (\d+)", open(d + "/new.kicad_pcb").read())[1]); q = open(d + "/new.kicad_pcb").read(); q = re.sub(r"\(scale 1\.25\)", "(rotate 30) (scale 1.25)", q); q = re.sub(r"\(scale 1\.5\)", "(rotate 90) (scale 1.5)", q); w("new.kicad_pcb", q); w("old.kicad_pro", "{}"); w("new.kicad_pro", "{}")
    if os.environ.get("KEEP"): shutil.copytree(d, os.environ["KEEP"], dirs_exist_ok=True)
    def run(job):
        who, b, part = job; mine = [(i, *c) for i, c in enumerate(cases) if part is None or i % 4 == part]; tag = f"{who}-{b}{'' if part is None else part}"; sock = f"{d}/{tag}"; cmd = [pkg + "/bin/kicad-blood-ipc"] if who == "ours" else [kic + "/bin/kicad-cli", "api-server"]
        p = subprocess.Popen(cmd + ["--socket", sock, "--parent-pid", str(os.getpid())], env=dict(env, KICAD_CONFIG_HOME=f"{d}/cfg{tag}"), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); out = {}; a = None
        try:
            for _ in range(900):
                try:
                    c = Client(sock); a = c.send("kiapi.common.commands.OpenDocument", num(1, 3) + ld(2, f"{d}/{b}.kicad_pcb"))
                    if a[0] == "AS_OK": break
                except (OSError, EOFError) as e: a = e
                time.sleep(.1)
            else: sys.exit(f"{who} {b}: {a}")
            doc = ld(1, one(a[3], 1)); os.makedirs(f"{d}/{tag}.pretty", exist_ok=True)
            for i, n, u in mine:
                s = c.send("kiapi.backplane.SaveFootprintToLibrary", doc + ld(2, ld(1, u)) + ld(3, f"{d}/{tag}.pretty") + ld(4, f"F{i}")); q = f"{d}/{tag}.pretty/F{i}.kicad_mod"; out[n] = "" if os.path.exists(q) else f"{s[0]} {s[1]}"
            if V: print(who, b, "saved after", round(time.time() - T0), "s", file=sys.stderr)
            r = subprocess.run([kic + "/bin/kicad-cli", "fp", "upgrade", "--force", "-o", f"{d}/{tag}-read.pretty", f"{d}/{tag}.pretty"], capture_output=True, text=True, env=dict(env, KICAD_CONFIG_HOME=f"{d}/cfgu{tag}"))
            for i, n, u in mine:
                q = f"{d}/{tag}-read.pretty/F{i}.kicad_mod"; out[n] = out[n] or (body(q) if os.path.exists(q) else "KiCad cannot read it: " + (r.stdout + r.stderr)[-150:])
            return out
        finally: p.kill(); p.wait()
    from concurrent.futures import ThreadPoolExecutor
    # KiCad takes a while for each, so four of its servers share the work.
    jobs = [("ours", b, None) for b in ("old", "new")] + [("kicad", b, part) for b in ("old", "new") for part in range(4)]; got = collections.defaultdict(dict)
    with ThreadPoolExecutor(10) as ex:
        for (x, b, _), out in zip(jobs, ex.map(run, jobs)): got[x, b].update(out)
    if os.environ.get("KEEP"): shutil.copytree(d, os.environ["KEEP"], dirs_exist_ok=True, ignore=lambda at, names: [n for n in names if not n.endswith((".pretty", ".kicad_mod", ".kicad_pcb", ".kicad_pro"))])
    for b in ("old", "new"):
        tally = collections.defaultdict(list); n_ok = 0
        for n, _ in cases:
            k, o = got["kicad", b][n], got["ours", b][n]
            if isinstance(k, str) or isinstance(o, str): r = [("no file", str(k)[:150] if isinstance(k, str) else "saved", str(o)[:150] if isinstance(o, str) else "saved")]
            else: r = diff(*[[c for c in z if c[0] in ('dimension', 'barcode', 'table', 'image', 'pad')] for z in (k, o)])
            # a board of an older format is saved in its own format by ours
            r = [q for q in r if "version" not in q[0]]
            if r: bad += 1; tally[" ".join(n.split()[:-2]), n[-1]].append((n, r))
            else: n_ok += 1
        print(f"== {b}: {n_ok} of {len(cases)} the same")
        for (k, s), l in tally.items(): print(f"  {k} {s}: {len(l)} differ; {l[0][0]}: {l[0][1][:4 if V else 1]}"[:900 if V else 330])
sys.exit(bool(bad))
