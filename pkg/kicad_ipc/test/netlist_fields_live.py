"""netlist_fields_live.py PACKAGE KICAD [-v] [name...]: what ImportNetlist makes of a board besides its nets, by KiCad's own server and by
ours. The netlists of KiCad's demo projects get other values, fields, sheets, filters, classes and marks; the reports must have the
same lines, and the boards, as KiCad reads them, the same footprints. Every board goes in its own format and in the newest one.
Two differences are meant, and only these are allowed:
- KiCad writes its newest format, ours keeps the board's. What that cannot hold is left out, and a line "Not stored for" says so.
- KiCad marks every part "Do not place" whose board footprint has another library name than the netlist's. That is made for several
  footprints of one reference in design variants; a part with a single footprint would be missing in assembly. Ours leaves it."""
import collections, os, re, shutil, subprocess, sys, tempfile, time
from concurrent.futures import ThreadPoolExecutor
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from kipc import Client, ld, one, varint
V = "-v" in sys.argv; a = [x for x in sys.argv[1:] if x != "-v"]; pkg, kic = map(os.path.abspath, a[:2]); only = a[2:]; num = lambda i, v: varint(i << 3) + varint(v)
DEMOS = kic + "/share/kicad/demos"; C = "kiapi.common.commands."
BOARDS = [b for b in ("ecc83/ecc83-pp", "ecc83/ecc83-pp_v2", "interf_u/interf_u", "pic_programmer/pic_programmer", "complex_hierarchy/complex_hierarchy", "stickhub/StickHub", "multichannel/multichannel_mixer") if not only or b.split("/")[1] in only]
NEWEST = 20261031
def tree(t):
    st = [[]]
    for m in re.finditer(r'"(?:[^"\\]|\\.)*"|[()]|[^\s()"]+', t):
        w = m.group()
        if w == "(": st.append([])
        elif w == ")": l = st.pop(); st[-1].append(l)
        else: st[-1].append(w)
    return st[0][0]
def changed(net):
    """Every few components something else; deterministic."""
    parts = re.split(r'(?=\n\s*\(comp\s+\(ref )', net); n = 0
    for i in range(1, len(parts)):
        p = parts[i]; n += 1; cut = p.index("(sheetpath"); add = ""
        if n % 5 == 1: p = re.sub(r'\(value "[^"]*"\)', '(value "other 1k")', p, count=1); cut = p.index("(sheetpath")
        if n % 4 == 1: add += '(property (name "dnp"))'
        if n % 4 == 2: add += '(property (name "exclude_from_bom"))'
        if n % 6 == 3: add += '(property (name "exclude_from_pos_files"))'
        if n % 6 == 4: add += '(property (name "exclude_from_sim"))'
        if n % 7 == 5: add += '(property (name "ki_fp_filters") (value "R_* C?"))'
        if n % 9 == 2: add += '(component_classes (class "zz") (class "aa"))'
        if n % 9 == 3: add += '(duplicate_pin_numbers_are_jumpers "1")'
        if n % 9 == 4: add += '(jumper_pin_groups (group (pin "1") (pin "2")))'
        p = p[:cut] + add + p[cut:]
        if n % 8 == 3: p = re.sub(r'\(names "[^"]*"\)', '(names "/else where/")', p, count=1)
        new = '(field (name "Tolerance") "5 \\"%") (field (name "Datasheet") "http://x/y")' if n % 3 == 0 else '(field (name "Empty"))' if n % 11 == 1 else ""
        if new: p = p.replace("(fields", "(fields " + new, 1) if "(fields" in p else p.replace("(sheetpath", f"(fields {new}) (sheetpath", 1)
        parts[i] = p
    return "".join(parts)
def serve(who, folder, name, dry, mode):
    q = tempfile.mkdtemp(prefix=who, dir=top); d = q + "/p"; shutil.copytree(folder, d); ours = who == "ours"
    env = dict(os.environ, XDG_CACHE_HOME=q + "/c", KICAD_CONFIG_HOME=q + "/cfg"); env.pop("KICAD_SHARE", None)
    p = subprocess.Popen(([pkg + "/bin/kicad-blood-ipc"] if ours else [kic + "/bin/kicad-cli", "api-server"]) + ["--socket", q + "/s", "--parent-pid", str(os.getpid())], env=dict(env, KICAD_RUNTIME=pkg) if ours else env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        r = None
        for _ in range(900):
            try:
                c = Client(q + "/s"); r = c.send(C + "OpenDocument", num(1, 3) + ld(2, f"{d}/{name}.kicad_pcb"))
                if r[0] == "AS_OK": break
            except (OSError, EOFError) as x: r = x
            time.sleep(.1)
        else: return f"{who}: {r}", None, None
        doc = ld(1, one(r[3], 1)); r = c.send("kiapi.board.commands.ImportNetlist", doc + ld(2, d + "/b.net") + num(3, dry) + num(4, mode))
        if r[0] != "AS_OK": return f"{who}: {r[:2]}", None, None
        text = one(c.send(C + "SaveDocumentToString", doc)[3], 2).decode()
    finally: p.kill(); p.wait()
    if ours:
        f = q + "/after.kicad_pcb"; open(f, "w").write(text); u = subprocess.run([kic + "/bin/kicad-cli", "pcb", "upgrade", "--force", f], capture_output=True, text=True, env=env)
        if "Success" not in u.stdout + u.stderr: return "KiCad cannot read ours: " + (u.stdout + u.stderr)[:300], None, None
        text = open(f).read()
    return [one(r[3], i, 0) for i in (1, 2, 3)], one(r[3], 4, b"").decode().splitlines(), text
SKIP = ("version", "generator", "generator_version", "uuid")
def feet(t):
    def bare(n): return [bare(c) if isinstance(c, list) else c for c in n if not (isinstance(c, list) and c and c[0] in SKIP)]
    out = collections.defaultdict(list)
    for x in tree(t):
        if x[0] == "footprint": out[next(c[1] for c in x if c[0] == "uuid")] = bare(x)
    return out
SINCE = {"units": 20250909, "component_classes": 20240928, "jumper_pad_groups": 20250324, "duplicate_pad_numbers_are_jumpers": 20250324}
SAID = {"unit metadata": "units", "component class": "component_classes", "jumper pad groups": "jumper_pad_groups", "'duplicate pad numbers are jumpers' attribute": "duplicate_pad_numbers_are_jumpers", "'exclude from simulation' attribute": "sim"}
def allowed(kr, orr, version, marked):
    """The reports without the two differences that are meant; what is wrong about those."""
    bad = []; kr, orr = list(kr), list(orr)
    for r in re.findall(r"^Footprint of (.+?) changed: ", "\n".join(kr), re.M):
        for w in ("Add", "Added"):
            l = f"{w} {r} 'Do not place' fabrication attribute."
            if kr.count(l) > (r in marked): del kr[len(kr) - 1 - kr[::-1].index(l)]  # a dry run says it twice of a part that is marked
    for l in [l for l in orr if l.startswith("Not stored for ")]:
        orr.remove(l); m = re.fullmatch(r"Not stored for (.+?): (.+)\. The board has format (\d+), which cannot hold it\.", l); key = m and SAID.get(m[2])
        if not key or int(m[3]) != version or version >= dict(SINCE, sim=20260828)[key]: bad.append("not allowed: " + l); continue
        verb = "(Changed|Change|Removed|Remove) %s component class .*" if key == "component_classes" else "(Updated|Update|Added|Add|Removed|Remove) %s " + re.escape(m[2]) + r"\.?"
        hit = next((x for x in kr if re.fullmatch(verb % re.escape(m[1]), x)), None)
        if hit: kr.remove(hit)
        else: bad.append("KiCad does not say: " + l)
    return kr, orr, bad
def blocks(r):
    """The lines about each part in their order; KiCad takes the parts by footprint, ours as in the netlist."""
    o, now = {}, None
    for l in r:
        if l.startswith("Processing symbol "): now = o.setdefault(l, [])
        elif l.startswith("No footprint defined") or l.startswith("Footprint of ") or l.startswith("Add net ") or l.endswith("not found in") or " not found in " in l: continue
        elif re.match(r"Removed? unused|.*Total warnings|Reconnect(ed)? via|Symbol .* has pins", l) or not l: now = None
        elif now is not None: now.append(l)
    return o
def near(x): return [near(c) for c in x] if isinstance(x, list) else f"{round(float(x), 5) + 0.0:g}" if isinstance(x, str) and re.fullmatch(r"-?\d+\.\d+", x) else x
def by_name(x):
    o = collections.defaultdict(list)
    for c in x[2:]: o[c[0] + (" " + c[1] if c[0] == "property" and len(c) > 3 else " of the library" if c[0] == "property" else "")].append(c)
    return o
def compare(task):
    b, newest, what, dry, mode = task; stem = b.split("/")[1]; d = tempfile.mkdtemp(prefix="in", dir=top) + "/p"; shutil.copytree(f"{DEMOS}/{os.path.dirname(b)}", d)
    env = dict(os.environ, KICAD_CONFIG_HOME=d + "-cfg"); subprocess.run([kic + "/bin/kicad-cli", "sch", "export", "netlist", "-o", d + "/b.net", f"{d}/{stem}.kicad_sch"], check=True, capture_output=True, env=env)
    if newest: subprocess.run([kic + "/bin/kicad-cli", "pcb", "upgrade", "--force", f"{d}/{stem}.kicad_pcb"], check=True, capture_output=True, env=env)
    if what == "changed": t = changed(open(d + "/b.net").read()); open(d + "/b.net", "w").write(t)
    (kc, kr, kt), (oc, orr, ot) = [serve(w, d, stem, dry, mode) for w in ("kicad", "ours")]; name = f"{stem} {'newest' if newest else 'own'} {what} {'dry ' if dry else ''}{'by reference' if mode == 2 else 'by id'}"; bad = []
    if kr is None or orr is None: return name, [str(kc if kr is None else "") + str(oc if orr is None else "")]
    if kc != oc: bad.append(f"counts {kc} {oc}")
    version = int(re.search(r"\(version (\d+)", open(f"{d}/{stem}.kicad_pcb").read())[1]); net = open(d + "/b.net").read()
    marked = {re.search(r'\(ref "([^"]*)"', p)[1] for p in re.split(r'(?=\(comp\s+\(ref )', net)[1:] if '(name "dnp")' in p.split("(nets")[0]}
    other = set(re.findall(r"^Footprint of (.+?) changed: ", "\n".join(kr), re.M)) - marked
    kr, orr, bad2 = allowed(kr, orr, version, marked); bad += bad2[:3]
    x, y = collections.Counter(kr), collections.Counter(orr)
    if x != y: bad.append(f"report: {sum((x - y).values())} only KiCad {list((x - y).items())[:9 if V else 3]}; {sum((y - x).values())} only ours {list((y - x).items())[:9 if V else 3]}")
    elif blocks(kr) != blocks(orr): bad.append("report in another order: " + str(next((p, blocks(kr)[p], blocks(orr)[p]) for p in blocks(kr) if blocks(kr)[p] != blocks(orr)[p])))
    k, o = feet(kt), feet(ot)
    if set(k) != set(o): bad.append(f"footprints {len(k)} {len(o)}")
    seen = collections.defaultdict(list)
    for u in set(k) & set(o):
        p, q = by_name(near(k[u])), by_name(near(o[u])); who = next((c[2].strip('"') for c in k[u] if c[:2] == ["property", '"Reference"']), "")
        for key, since in SINCE.items():
            if version < since: p.pop(key, None); q.pop(key, None)
        for side, drop in ((p, (["exclude_from_sim"] if version < 20260828 else []) + (["dnp"] if who in other else [])), (q, ["exclude_from_sim"] if version < 20260828 else [])):
            if "attr" in side: side["attr"] = [[z for z in side["attr"][0] if z not in drop]]
            if side.get("attr") == [["attr"]]: del side["attr"]
        for h in sorted(set(p) | set(q)):
            if p.get(h) != q.get(h): seen[h].append((p.get(h), q.get(h)))
    for h, l in seen.items():
        m = [z for z in l if sorted(map(str, z[0] or [])) != sorted(map(str, z[1] or []))]
        if m: bad.append(f"{h}: {len(m)} differ, KiCad {str(m[0][0])[:400 if V else 130]} ours {str(m[0][1])[:400 if V else 130]}")
    return name, bad
with tempfile.TemporaryDirectory(prefix="nf", ignore_cleanup_errors=True) as top:
    tasks = [(b, n, w, dry, mode) for b in BOARDS for n in (False, True) for w, dry, mode in (("as it is", 0, 1), ("changed", 0, 1), ("changed", 1, 2))]; wrong = 0
    with ThreadPoolExecutor(8) as ex:
        for name, bad in ex.map(compare, tasks):
            wrong += bool(bad); print(("DIFFERS " if bad else "same    ") + name, flush=True)
            for l in bad: print("     " + l)
print(len(tasks) - wrong, "of", len(tasks), "the same"); sys.exit(bool(wrong))
