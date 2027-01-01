"""library_place_live.py PACKAGE KICAD [OLDPACKAGE] [-v]: 60 library footprints with a dimension, barcode, table or picture, at five angles on both
sides of a board, in an older and in the newest format. KiCad's own server places them; ours places them, updates emptied ones from the
library, swaps them in by netlist, and opens a board that has the places behind the parts, as earlier versions wrote it. KiCad reads
all of them, and every child must be as in its own. KICAD is a KiCad 17.5 folder; with OLDPACKAGE, a released 18.3 to 18.7, a board
that this one wrote is opened, too, and opening the result again must change nothing. Needs Pillow."""
import base64, collections, hashlib, io, os, re, struct, subprocess, sys, tempfile, time
from concurrent.futures import ThreadPoolExecutor
here = os.path.dirname(os.path.abspath(__file__)); V = "-v" in sys.argv; old187 = ([x for x in sys.argv[1:] if not x.startswith("-")] + [""])[2]; pkg, kic = map(os.path.abspath, [x for x in sys.argv[1:] if not x.startswith("-")][:2])
# The footprints, the layers and the reader are those of the test for saving drawings.
exec(compile(open(here + "/library_drawings_live.py").read().split("bad = 0; T0")[0].replace("only = a[2]", "only = None and a[2]"), "drawings", "exec"))
from PIL import Image
K["box"] = lambda s: f'(fp_text_box "box" (start 1 2) (end 5 4) (margins 0.5 0.6 0.7 0.8) {L(s, "X.SilkS")} {uid()} {E("left top")} (border yes) (stroke (width 0.1) (type solid)))'
K["point"] = lambda s: f'(point (at 2 1) (size 1) {L(s, "X.SilkS")} {uid()})'
T = E(); HEAD = '(generator "pcbnew") (generator_version "10.0")'; names = {f"F{i}": k for i, k in enumerate(K)}
spots = [(n, an, s, 30 + 25 * (i * 10 + j * 2 + (s == "B") - (i * 10 + j * 2 + (s == "B")) // 40 * 40), 30 + 25 * ((i * 10 + j * 2 + (s == "B")) // 40)) for i, n in enumerate(names) for j, an in enumerate(A) for s in "FB"]
board_angle = lambda an, s: (180 - an if s == "B" else an) % 360
sym = lambda i: f"00000000-0000-4000-9000-{i:012d}"
def library(d, new):
    os.makedirs(d); cnt[0] = 0
    for n, k in names.items():
        t = (f'(footprint "{n}" (version 20260206) {HEAD} (layer "F.Cu") (property "Reference" "REF**" (at 0 5 0) (layer "F.SilkS") {uid()} {T}) (property "Value" "{n}" (at 0 6 0) (layer "F.Fab") {uid()} {T}) '
             f'(property "Datasheet" "" (at 0 0 0) (layer "F.Fab") (hide yes) {uid()} {T}) (property "Description" "" (at 0 0 0) (layer "F.Fab") (hide yes) {uid()} {T}) (attr smd) (fp_text user "t" (at 1 2 45) (layer "F.SilkS") {uid()} {E("left")}) '
             f'(fp_line (start 0 1) (end 3 1) (stroke (width 0.1) (type solid)) (layer "F.SilkS") {uid()}) {K[k]("F")} (pad "1" smd rect (at -1 0.5 30) (size 3 1) (layers "F.Cu" "F.Mask") {uid()}))')
        open(f"{d}/{n}.kicad_mod", "w").write(t)
    if new:
        r = subprocess.run([kic + "/bin/kicad-cli", "fp", "upgrade", "--force", "-o", d + "-new", d], capture_output=True, text=True); os.rename(d, d + "-old"); os.rename(d + "-new", d)
        for n, k in names.items():
            p = f"{d}/{n}.kicad_mod"; t = open(p).read(); assert "20261031" in t, r.stdout + r.stderr
            if k.startswith("img rot"): t = re.sub(r"(\(image[\s\S]*?\(layer \"[^\"]*\"\))", rf"\1 (rotate {k[7:]})", t)
            open(p, "w").write(t)
def board(ver, parts=""): return f'(kicad_pcb (version {ver}) {HEAD} (general (thickness 1.6)) (paper "A4") (layers {LY}) {parts}\n)\n'
def emptied(ver, lib):
    o = []
    for i, (n, an, s, x, y) in enumerate(spots):
        r = board_angle(an, s); at = f"(transform (translate {x} {y}) (rotate {r}) (scale 1 1))" if ver > 20260616 else f"(at {x} {y} {r})"; L1 = lambda l: f'(layer "{s}.{l}")'
        o.append(f'\n(footprint "{lib}:{n}" {L1("Cu")} (uuid "{sym(i)}") {at} (path "/{sym(i)}") (property "Reference" "U{i}" (at 0 5 {r}) {L1("SilkS")} {T}) (property "Value" "{n}" (at 0 6 {r}) {L1("Fab")} {T}) (attr smd) (pad "1" smd rect (at 0 0 {r}) (size 1 1) (layers "{s}.Cu") (net "N") (pinfunction "PF")))')
    return board(ver, "".join(o))
def places_last(t):
    # The place stands behind the pads, which KiCad then turns along, and in front of the drawings, which must stay.
    out = []; done = 0; depth = 0; start = {}; kids = []
    for m in re.finditer(r'"(?:[^"\\]|\\.)*"|[()]', t):
        if m.group() == "(": depth += 1; start[depth] = m.start(); kids = [] if depth == 2 else kids
        elif m.group() == ")":
            a0 = start[depth]
            if depth == 3: kids.append(t[a0:m.end()])
            if depth == 2 and t.startswith("(footprint", a0) and kids:
                late = lambda k: re.match(r"\((dimension|barcode|image|table|fp_text_box|point)\b", k); place = [k for k in kids if re.match(r"\((at|transform)\b", k)]
                out += [t[done:t.index(kids[0], a0)], "\n".join([k for k in kids if k not in place and not late(k)] + place + [k for k in kids if late(k)])]; done = m.start()
            depth -= 1
    return "".join(out) + t[done:]
def pixels(n):
    if n and n[0] == "data":
        im = Image.open(io.BytesIO(base64.b64decode("".join(c.strip('"') for c in n[1:])))); return ["data", str(im.size), hashlib.md5(im.convert("RGBA").tobytes()).hexdigest()]
    if n and n[0] == "property" and n[1] == '"Reference"': n = n[:2] + ["a name of its own"] + n[3:]
    return [pixels(c) if isinstance(c, list) else c for c in n if not (isinstance(c, list) and c and c[0] in ("version", "generator", "generator_version", "uuid", "members", "net", "pinfunction", "path", "sheetname", "sheetfile", "units"))]
def parts(t): return {(round(float(p[1]), 3), round(float(p[2]), 3)): pixels(x) for x in tree(t) if x[0] == "footprint" for p in [next(c for c in next(c for c in x if c[0] == "transform") if c[0] == "translate")]}
def job(task):
    who, ver, how, text = task; new = ver > 20260616; q = tempfile.mkdtemp(prefix=f"{how}{ver}", dir=top); w = lambda n, t: open(f"{q}/{n}", "w").write(t)
    w("fp-lib-table", f'(fp_lib_table (version 7) (lib (name "L") (type "KiCad") (uri "{top}/{"new" if new else "old"}.pretty") (options "") (descr "")))'); w("b.kicad_pro", "{}"); w("b.kicad_pcb", text)
    env = dict(os.environ, XDG_CACHE_HOME=q + "/c", KICAD_CONFIG_HOME=q + "/cfg"); env.pop("KICAD_SHARE", None); ours = who != "kicad"; run = old187 if who == "old" else pkg
    p = subprocess.Popen(([run + "/bin/kicad-blood-ipc"] if ours else [kic + "/bin/kicad-cli", "api-server"]) + ["--socket", q + "/s", "--parent-pid", str(os.getpid())], env=dict(env, KICAD_RUNTIME=run) if ours else env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        a = None
        for _ in range(600):
            try:
                c = Client(q + "/s"); a = c.send("kiapi.common.commands.OpenDocument", num(1, 3) + ld(2, q + "/b.kicad_pcb"))
                if a[0] == "AS_OK": break
            except (OSError, EOFError) as x: a = x
            time.sleep(.1)
        else: sys.exit(f"{who}: {a}")
        doc = ld(1, one(a[3], 1)); good = lambda r, what: r if r[0] == "AS_OK" else sys.exit(f"{who} {ver} {how} {what}: {r[:2]}")
        if how == "place":
            c.send("kiapi.common.commands.LoadAllLibraries", num(1, 2))
            for n, an, s, x, y in spots:
                b = ld(1, doc) + ld(2, ld(1, "L") + ld(2, n)) + ld(3, num(1, x * 10**6) + num(2, y * 10**6)) + ld(4, varint(1 << 3 | 1) + struct.pack("<d", an)) + num(5, 3 if s == "F" else 34)
                for _ in range(300):
                    r = c.send("kiapi.board.commands.PlaceFootprintFromLibrary", b)
                    if r[0] == "AS_OK" or "not found" not in r[1]: break
                    time.sleep(.1)  # KiCad reads its libraries in the background
                good(r, n)
        elif how == "update": good(c.send("kiapi.backplane.UpdateFootprintsFromLibrary", doc + num(5, 1)), "")
        elif how == "import":
            w("n.net", '(export (version "E") (components ' + "".join(f'(comp (ref "U{i}") (value "{n}") (footprint "L:{n}") (sheetpath (names "/") (tstamps "/")) (tstamps "{sym(i)}"))' for i, (n, *_) in enumerate(spots)) + ') (nets (net (code "1") (name "N") ' + "".join(f'(node (ref "U{i}") (pin "1"))' for i in range(len(spots))) + ")))")
            good(c.send("kiapi.board.commands.ImportNetlist", doc + ld(2, q + "/n.net") + num(6, 1)), "")
        t = one(good(c.send("kiapi.common.commands.SaveDocumentToString", doc), "save")[3], 2).decode()
    finally: p.kill(); p.wait()
    if not ours: return t, parts(t)
    # KiCad reads a footprint's own text of a dimension right, but writes it where it then reads it wrong: one pass only.
    w("after.kicad_pcb", t); r = subprocess.run([kic + "/bin/kicad-cli", "pcb", "upgrade", "--force", q + "/after.kicad_pcb"], capture_output=True, text=True, env=env)
    if "Success" not in r.stdout + r.stderr: sys.exit(f"KiCad cannot read {ver} {how}: {(r.stdout + r.stderr)[:300]}")
    return t, parts(open(q + "/after.kicad_pcb").read())
VERS = (20260206, 20261031); bad = 0
with tempfile.TemporaryDirectory(prefix="pl", ignore_cleanup_errors=True) as top:
    library(top + "/old.pretty", False); library(top + "/new.pretty", True)
    with ThreadPoolExecutor(8) as ex:
        kicad = {v: ex.submit(job, ("kicad", v, "place", board(v))) for v in VERS}
        first = {v: ex.submit(job, ("ours", v, "place", board(v))) for v in VERS}
        rest = {(v, h): ex.submit(job, ("ours", v, h, emptied(v, l))) for v in VERS for h, l in (("update", "L"), ("import", "OLD"))}
        last = {v: places_last(first[v].result()[0]) for v in VERS}
        rest |= {(v, "reopen"): ex.submit(job, ("ours", v, "reopen", last[v])) for v in VERS}
        if old187:
            written = ex.submit(job, ("old", VERS[0], "place", board(VERS[0]))).result()[0]
            rest[VERS[0], "as the old one saved it"] = ex.submit(job, ("ours", VERS[0], "reopen", written))
        all_of = {**{(v, "place"): first[v] for v in VERS}, **rest}
        for (v, h), f in sorted(all_of.items()):
            t, o = f.result(); again = h in ("reopen", "as the old one saved it") and ex.submit(job, ("ours", v, "reopen", t)).result()[0] != t; bad += again
            k = kicad[v].result()[1]; n_ok = 0; seen = collections.defaultdict(list)
            for n, an, s, x, y in spots:
                by = lambda z: {q: sorted((c for c in z if isinstance(c, list) and c[0] + (c[1] if c[0] == "property" else "") == q), key=str) for q in {c[0] + (c[1] if c[0] == "property" else "") for c in z if isinstance(c, list)}}
                p, q = by(k[x, y]), by(o.get((x, y), [])); r = [(h2, d) for h2 in sorted(set(p) | set(q)) for d in diff(p.get(h2, []), q.get(h2, []))]
                if h == "update": r = [z for z in r if z[0] not in ('property"Reference"', 'property"Value"')]  # these stay as they are on the board
                if r: seen[names[n], s].append((an, r))
                else: n_ok += 1
            ids = re.findall(r'\n\s*\(footprint "[^"]*"[\s\S]{0,80}?\(uuid "([^"]+)"', t); kept = h not in ("update", "import") or len(re.findall(r'\(net "N"\)', t)) >= len(spots) and (h == "import" or t.count('"PF"') == len(spots))
            print(f"{v} {h}: {n_ok} of {len(spots)} as KiCad places them" + ("; opening it again changes it" if again else "") + ("" if kept else "; the pads lost their net") + ("" if len(set(ids)) == len(spots) or "old" in h else f"; only {len(set(ids))} ids"))
            bad += len(spots) - n_ok + (not kept) + (len(set(ids)) != len(spots) and "old" not in h)
            for (n, s), l in list(seen.items())[:99 if V else 4]: print(f"   {n} {s}: {len(l)} differ; at {l[0][0]}: {str(l[0][1][:3])[:600 if V else 250]}")
sys.exit(bool(bad))
