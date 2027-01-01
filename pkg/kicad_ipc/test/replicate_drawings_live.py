"""replicate_drawings_live.py PACKAGE KICAD [-v]: ten channels of 62 footprints with dimensions, barcodes, tables, pictures, text boxes
and points, one channel for each of five angles on both sides. ReplicateLayout copies one channel onto the nine others, by PACKAGE and
by KiCad's own server, in an older and in the newest format. KiCad reads what ours saved; every child must be as in its own.
KICAD is a KiCad 17.5 folder. Needs Pillow."""
import os, sys
here = os.path.dirname(os.path.abspath(__file__))
exec(compile(open(here + "/library_place_live.py").read().split("VERS = (")[0], "placing", "exec"))
exec(compile("def by_id" + open(here + "/flip_turn_live.py").read().split("def by_id")[1].split("bad = 0; HOW")[0], "comparing", "exec"))
B64 = (1 << 64) - 1; CC = "kiapi.common.commands."
chan = lambda an, s: f"/C{an}{s}/"
def channels(t):
    """Gives every footprint a name and its sheet; each kind has one footprint in every channel."""
    at = {(x, y): (i, n, an, s) for i, (n, an, s, x, y) in enumerate(spots)}; out = []; sheets = {}
    for p in re.split(r'(?=\n\s*\(footprint ")', t):
        m = re.search(r"\((?:translate|at) (\S+) ([^\s)]+)", p) if "(footprint" in p else None
        if m:
            i, n, an, s = at[float(m[1]), float(m[2])]; sh = sheets.setdefault((an, s), f"00000000-0000-4000-a000-{len(sheets):012d}")
            p = p.replace('"REF**"', f'"U{i + 1}"', 1).replace("(attr smd)", f'(path "/{sh}/{sym(i)}") (sheetname "{chan(an, s)}") (sheetfile "c.kicad_sch") (attr smd)', 1)
        out.append(p)
    return "".join(out)
def act(task):
    who, ver, src, text = task; ours = who == "ours"; q = tempfile.mkdtemp(prefix=f"r{ver}", dir=top); f = q + "/b.kicad_pcb"; open(f, "w").write(text); open(q + "/b.kicad_pro", "w").write("{}")
    env = dict(os.environ, XDG_CACHE_HOME=q + "/c", KICAD_CONFIG_HOME=q + "/cfg"); env.pop("KICAD_SHARE", None)
    p = subprocess.Popen(([pkg + "/bin/kicad-blood-ipc"] if ours else [kic + "/bin/kicad-cli", "api-server"]) + ["--socket", q + "/s", "--parent-pid", str(os.getpid())], env=dict(env, KICAD_RUNTIME=pkg) if ours else env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        a = None
        for _ in range(600):
            try:
                c = Client(q + "/s"); a = c.send(CC + "OpenDocument", num(1, 3) + ld(2, f))
                if a[0] == "AS_OK": break
            except (OSError, EOFError) as x: a = x
            time.sleep(.1)
        else: sys.exit(f"{who}: {a}")
        doc = ld(1, one(a[3], 1)); others = [(an, s) for an in A for s in "FB" if (an, s) != src]; body = doc + ld(2, chan(*src)) + num(3, 2)
        for i, o in enumerate(others):
            turn = (0, 90, 180, 37)[i % 4]; body += ld(4, ld(1, chan(*o)) + num(2, 2) + ld(3, num(1, 11000000 * i) + num(2, 7000000 * (i + 1))) + ld(4, varint(1 << 3 | 1) + struct.pack("<d", turn)))
        if anchor: body += ld(14, f"U{1 + next(i for i, (n, an, s, *_) in enumerate(spots) if (an, s) == src)}")
        r = c.send("kiapi.backplane.ReplicateLayout", body)
        if r[0] != "AS_OK": sys.exit(f"{who} {ver} {src}: {r[:2]}")
        failed = [(bytes(one(v, 1)), bytes(one(v, 4, b"")), [bytes(w) for k, _, w in fields(v) if k == 5][:2]) for n, _, v in fields(r[3]) if n == 7 and not one(v, 3, 0)]
        if failed: sys.exit(f"{who} {ver} {src}: {failed[:3]}")
        t = one(c.send(CC + "SaveDocumentToString", doc)[3], 2).decode()
    finally: p.kill(); p.wait()
    if not ours: return by_id(t)
    w = q + "/after.kicad_pcb"; open(w, "w").write(t); r = subprocess.run([kic + "/bin/kicad-cli", "pcb", "upgrade", "--force", w], capture_output=True, text=True, env=env)
    if "Success" not in r.stdout + r.stderr: sys.exit(f"KiCad cannot read {ver} {src}: {(r.stdout + r.stderr)[:300]}")
    return by_id(open(w).read())
anchor = "--outline" not in sys.argv; bad = 0; SRC = ((A[0], "F"), (A[3], "B"))
with tempfile.TemporaryDirectory(prefix="rl", ignore_cleanup_errors=True) as top:
    library(top + "/old.pretty", False); library(top + "/new.pretty", True)
    with ThreadPoolExecutor(6) as ex:
        start = {v: ex.submit(job, ("ours", v, "place", board(v))) for v in (20260206, 20261031)}; text = {v: channels(start[v].result()[0]) for v in start}
        runs = {(v, s, w): ex.submit(act, (w, v, s, text[v])) for v in start for s in SRC for w in ("ours", "kicad")}
        for v in start:
            was = by_id(text[v])
            for s in SRC:
                o, k = runs[v, s, "ours"].result(), runs[v, s, "kicad"].result(); seen = collections.defaultdict(list); fine = 0
                for i, z in k.items():
                    p, q = kids(z), kids(o.get(i, [])); r = [(g, d) for g in sorted(set(p) | set(q)) for d in diff(p.get(g, []), q.get(g, [])) if not near(d)]; what = names[re.search(r"F\d+", z[1]).group()] + (" over" if kids(was[i])["layer"] != kids(z)["layer"] else "")
                    if r: seen[what].append(r)
                    else: fine += 1
                bad += len(k) - fine; print(f"{v} from {chan(*s)}: {fine} of {len(k)} as KiCad's, {sum(kids(was[i])['layer'] != kids(z)['layer'] for i, z in k.items())} changed sides")
                for n, l in list(seen.items())[:99 if V else 8]: print(f"   {n}: {len(l)} differ: {str(l[0][:3])[:700 if V else 330]}")
sys.exit(bool(bad))
