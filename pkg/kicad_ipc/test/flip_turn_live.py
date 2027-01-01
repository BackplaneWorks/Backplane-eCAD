"""flip_turn_live.py PACKAGE KICAD [-v]: 620 footprints with dimensions, barcodes, tables, pictures, text boxes and points, at five
angles on both sides of a board in an older and in the newest format, are flipped both ways, turned, moved and given the other
side over the API by PACKAGE and by KiCad's own server. KiCad reads what ours saved, and every child must be as in its own.
KICAD is a KiCad 17.5 folder. Needs Pillow."""
import os, sys
here = os.path.dirname(os.path.abspath(__file__))
exec(compile(open(here + "/library_place_live.py").read().split("VERS = (")[0], "placing", "exec"))
B64 = (1 << 64) - 1; CC = "kiapi.common.commands."
def moved(x, y, an, s, how):
    """The fields of a FootprintInstance that change, for one that stands at x, y (mm) and an."""
    pos = lambda a, b: ld(2, num(1, a & B64) + num(2, b & B64)); ang = lambda a: ld(3, varint(1 << 3 | 1) + struct.pack("<d", a)); at = (x * 10**6, y * 10**6)
    turn = lambda d: (an + d + 180) % 360 - 180 or 0.0
    return {"move": pos(at[0] + 1234567, at[1] - 2000001) + ang(turn(0)), "turn90": pos(*at) + ang(turn(90)), "turn180": pos(*at) + ang(turn(180)), "turn37": pos(at[0] + 3000000, at[1] + 2000000) + ang(turn(37)),
            "side": pos(*at) + ang(turn(0)) + num(4, 34 if s == "F" else 3)}[how]
def act(task):
    who, ver, how, text = task; ours = who == "ours"; q = tempfile.mkdtemp(prefix=f"{how}{ver}", dir=top); f = q + "/b.kicad_pcb"; open(f, "w").write(text); open(q + "/b.kicad_pro", "w").write("{}")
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
        doc = ld(1, one(a[3], 1)); hdr = ld(1, doc); t0 = tree(text); ids = {}
        for x in t0:
            if x[0] == "footprint": ids[tuple(float(v) for v in next(c for c in (next((c for c in x if c[0] == "transform"), None) or [["at"]] + [c for c in x if c[0] == "at"]) if c[0] in ("translate", "at") and len(c) > 2)[1:3])] = next(c for c in x if c[0] == "uuid")[1].strip('"')
        assert len(ids) == len(spots)
        if how.startswith("flip"): r = c.send("kiapi.board.commands.FlipItems", hdr + b"".join(ld(2, ld(1, ids[x, y])) for *_, x, y in spots) + num(3, 1 if how == "flip left" else 2))
        else: r = c.send(CC + "UpdateItems", hdr + b"".join(ld(2, ld(1, "type.googleapis.com/kiapi.board.types.FootprintInstance") + ld(2, ld(1, ld(1, ids[x, y])) + moved(x, y, board_angle(an, s), s, how))) for n, an, s, x, y in spots))
        if r[0] != "AS_OK": sys.exit(f"{who} {ver} {how}: {r[:2]}")
        rows = [bytes(v) for n, _, v in fields(r[3]) if n == 3]; refused = [x for x in rows if one(one(x, 1) or b"", 1) not in (1, None)]
        if refused: sys.exit(f"{who} {ver} {how}: {len(refused)} refused, {refused[0][:200]}")
        t = one(c.send(CC + "SaveDocumentToString", doc)[3], 2).decode()
    finally: p.kill(); p.wait()
    if not ours: return by_id(t)
    w = q + "/after.kicad_pcb"; open(w, "w").write(t); r = subprocess.run([kic + "/bin/kicad-cli", "pcb", "upgrade", "--force", w], capture_output=True, text=True, env=env)
    if "Success" not in r.stdout + r.stderr: sys.exit(f"KiCad cannot read {ver} {how}: {(r.stdout + r.stderr)[:300]}")
    return by_id(open(w).read())
def by_id(t): return {next(c for c in x if c[0] == "uuid")[1].strip('"'): pixels(x) for x in tree(t) if x[0] == "footprint"}
def near(d):
    """KiCad rounds a place once more; an angle that a dimension works out from rounded points may be off by a 20,000th degree."""
    try: return abs(float(d[1]) - float(d[2])) <= (5e-5 if d[0].endswith("/gr_text2/at3") else 4.01e-6)
    except (ValueError, TypeError): return False
def kids(z):
    o = collections.defaultdict(list)
    for c in z:
        if isinstance(c, list): o[c[0] + (c[1] if c[0] == "property" else "")].append(c)
    return {k: sorted(v, key=str) for k, v in o.items()}
bad = 0; HOW = ("flip left", "flip top", "move", "turn90", "turn180", "turn37", "side")
with tempfile.TemporaryDirectory(prefix="ft", ignore_cleanup_errors=True) as top:
    library(top + "/old.pretty", False); library(top + "/new.pretty", True)
    with ThreadPoolExecutor(6) as ex:
        start = {v: ex.submit(job, ("ours", v, "place", board(v))) for v in (20260206, 20261031)}
        runs = {(v, h, w): ex.submit(act, (w, v, h, start[v].result()[0])) for v in start for h in HOW for w in ("ours", "kicad")}
        for v in start:
            for h in HOW:
                o, k = runs[v, h, "ours"].result(), runs[v, h, "kicad"].result(); seen = collections.defaultdict(list); fine = 0
                for i, z in k.items():
                    p, q = kids(z), kids(o.get(i, [])); r = [(g, d) for g in sorted(set(p) | set(q)) for d in diff(p.get(g, []), q.get(g, [])) if not near(d)]; what = names[re.search(r"F\d+", z[1]).group()]
                    if r: seen[what].append(r)
                    else: fine += 1
                bad += len(k) - fine; print(f"{v} {h}: {fine} of {len(k)} as KiCad's")
                for n, l in list(seen.items())[:99 if V else 5]: print(f"   {n}: {len(l)} differ: {str(l[0][:3])[:700 if V else 260]}")
sys.exit(bool(bad))
