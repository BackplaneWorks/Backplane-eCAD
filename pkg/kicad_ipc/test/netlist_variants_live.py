"""netlist_variants_live.py PACKAGE KICAD [-v] [name...]: design variants and groups of a netlist, by KiCad's own server and by ours. Netlists of
KiCad's demo projects get variants with marks, fields and other footprints, and nested groups. Each board goes through three netlists, each
first as a dry run, so that what one left is changed and taken away by the next; after each step the reports and the boards must be the same.
One difference is meant: KiCad says "Footprint of R1 changed" also when the board has the right one, if it finds that of a variant first."""
import os, sys
here = os.path.dirname(os.path.abspath(__file__))
exec(compile(open(here + "/netlist_fields_live.py").read().split("def serve(")[0], "fields", "exec"))
NAMES = ("Alpha", "beta", "Gamma two"); gid = lambda n: f"00000000-0000-4000-b000-{n:012d}"
def prepared(net, pcb, step):
    """The netlist of a step: the footprints are named as on the board."""
    libs = {}; net = re.sub(r"\(groups\s*\)|\(variants\s*\)", "", net)
    for x in tree(pcb):
        if x[0] == "footprint": libs[next(c[2] for c in x if c[0] == "property" and c[1] == '"Reference"')] = x[1]
    parts = re.split(r'(?=\n\s*\(comp\s+\(ref )', net.split("(libparts")[0]); rest = net[len("".join(parts)):]; paths = []; kinds = sorted(set(libs.values())); seed = step * 5
    for i in range(1, len(parts)):
        p = parts[i]; ref = re.search(r'\(ref ("[^"]*")', p)[1]; lib = libs.get(ref)
        if lib: p = re.sub(r'\(footprint "[^"]*"\)', lambda m: f"(footprint {lib})", p, count=1)
        sheet = re.search(r'\(sheetpath[\s\S]*?\(tstamps "([^"]*)"', p); own = re.search(r'\)\s*\(tstamps "([^"]*)"', p[sheet.end():]); paths.append((sheet[1] if sheet else "/") + own[1])
        vs = ""
        for k, n in enumerate(NAMES[:2 if step == 1 else 1 if step == 3 and swap else 3]):
            m = i * 7 + k * 3 + seed; says = ""
            if m % 3 == 0: says += f'(property (name "dnp") (value "{m % 2}"))'
            if m % 5 == 0: says += '(property (name "exclude_from_bom") (value "1"))'
            if m % 7 == 0: says += '(property (name "exclude_from_pos_files") (value "1"))'
            if m % 11 == 0: says += '(property (name "exclude_from_sim") (value "1"))'
            f = ""
            if m % 4 == 0: f += f'(field (name "Value") "{n} {m}")'
            if m % 6 == 1: f += f'(field (name "Extra") "e{m % 4}")'
            if swap and lib and m % 8 == 2: f += f'(field (name "Footprint") {kinds[m % len(kinds)]})'
            if f: says += f"(fields {f})"
            if says: vs += f'(variant (name "{n}") {says})'
        cut = p.index("(sheetpath"); parts[i] = p[:cut] + (f"(variants {vs})" if vs else "") + p[cut:]
    groups = ""
    if step != 3:
        cuts = [paths[a::6][:5] for a in range(4)]
        for g, ms in enumerate(cuts):
            if step == 2: ms = ms[1:] + cuts[(g + 1) % 4][:1]
            inner = [f"/{gid(g + 1)}"] if g in ((0, 2) if step == 1 else (0, 1)) else []
            groups += f'(group (name "G{g}{"x" if step == 2 and g == 1 else ""}") (uuid "/{gid(g)}") (lib_id "{"Lib:Block" if g == 3 else ""}") (members ' + "".join(f'(member (uuid "{m}"))' for m in ms + inner) + "))"
    said = "".join(f'(variant (name "{n}"){f" (description {chr(34)}d{step // 2}{chr(34)})" if k != 1 else ""})' for k, n in enumerate(NAMES) if k < (2 if step == 1 else 3)) if step != 3 else '(variant (name "Alpha"))'
    if step == 2: refs = re.findall(r'\(comp\s+(\(ref "[^"]*"\))', "".join(parts)); parts = ["".join(parts).replace(refs[0], '(ref "ZZ1")')]; rest = rest.replace(refs[0], '(ref "ZZ1")')
    return "".join(parts).rstrip() + f"\n(groups {groups}) (variants {said})\n" + rest
def session(task):
    who, folder, name, mode, upd = task; q = tempfile.mkdtemp(prefix=who, dir=top); d = q + "/p"; shutil.copytree(folder, d); ours = who == "ours"; out = []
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
        doc = ld(1, one(r[3], 1))
        for step in (1, 2, 3):
            for dry in (1, 0):
                r = c.send("kiapi.board.commands.ImportNetlist", doc + ld(2, f"{d}/{step}.net") + num(3, dry) + num(4, mode) + num(6, upd) + num(7, 1))
                if r[0] != "AS_OK": return out + [(step, dry, str(r[:2]), [], "")]
                text = one(c.send(C + "SaveDocumentToString", doc)[3], 2).decode() if not dry else ""
                if ours and text:
                    f = f"{q}/{step}.kicad_pcb"; open(f, "w").write(text); u = subprocess.run([kic + "/bin/kicad-cli", "pcb", "upgrade", "--force", f], capture_output=True, text=True, env=env)
                    if "Success" not in u.stdout + u.stderr: return out + [(step, dry, "KiCad cannot read ours: " + (u.stdout + u.stderr)[:200], [], "")]
                    text = open(f).read()
                out.append((step, dry, str([one(r[3], i, 0) for i in (1, 2, 3)]), one(r[3], 4, b"").decode().splitlines(), text))
    finally: p.kill(); p.wait()
    return out
def board(text):
    """What is told of variants and groups, with the names of parts in place of ids."""
    ids, parts, groups, listed = {}, collections.defaultdict(list), {}, []
    for x in tree(text):
        if x[0] == "footprint":
            ref = next(c[2] for c in x if c[0] == "property" and c[1] == '"Reference"') + " " + x[1]; ids[next(c[1] for c in x if c[0] == "uuid")] = ref
            parts[ref].append(str([sorted(next((c[1:] for c in x if c[0] == "attr"), []))] + [v for v in x if v[0] == "variant"] + [[c for c in x if c[0] == "path"]]))
        if x[0] == "group": groups[next(c[1] for c in x if c[0] == "uuid")] = x
        if x[0] == "variants": listed = x
    return {"variants": listed} | {k: sorted(v) for k, v in parts.items()} | {k: [x[1], [c for c in x if c[0] == "lib_id"], sorted(ids.get(m, m) for c in x if c[0] == "members" for m in c[1:])] for k, x in groups.items()}
def told(lines, dry):
    """KiCad sorts the parts by footprint, in no fixed order within one. The last part that leaves a group is not told of, whichever it is."""
    return lines if dry else [re.sub(r"^Removed \S+ from group", "Removed a part from group", l) for l in lines]
bad = n = 0; B = BOARDS if only else [b for b in BOARDS if b.split("/")[1] in ("pic_programmer", "interf_u", "complex_hierarchy", "multichannel_mixer")]
with tempfile.TemporaryDirectory(prefix="nv", ignore_cleanup_errors=True) as top:
    runs = []
    for b in B:
        stem = b.split("/")[1]; d0 = f"{DEMOS}/{os.path.dirname(b)}"; env = dict(os.environ, KICAD_CONFIG_HOME=top + "/cfg")
        for swap in (0, 1):
            d = f"{top}/{stem}{swap}"; shutil.copytree(d0, d); subprocess.run([kic + "/bin/kicad-cli", "sch", "export", "netlist", "-o", d + "/b.net", f"{d}/{stem}.kicad_sch"], check=True, capture_output=True, env=env)
            subprocess.run([kic + "/bin/kicad-cli", "pcb", "upgrade", "--force", f"{d}/{stem}.kicad_pcb"], check=True, capture_output=True, env=env); pcb = open(f"{d}/{stem}.kicad_pcb").read()
            for step in (1, 2, 3): open(f"{d}/{step}.net", "w").write(prepared(open(d + "/b.net").read(), pcb, step))
            runs += [(d, stem, mode, upd) for mode, upd in ((1, 0), (2, 1))]
    with ThreadPoolExecutor(int(os.environ.get("JOBS", "4"))) as ex:
        got = {(w, r): ex.submit(session, (w, *r)) for r in runs for w in ("kicad", "ours")}
        for r in runs:
            k, o = got["kicad", r].result(), got["ours", r].result(); label = f"{os.path.basename(r[0])} {'by reference' if r[2] == 2 else 'by id'}{' update' if r[3] else ''}"
            if len(k) != len(o): print(f"DIFFERS {label}: {len(k)} and {len(o)} steps", k[-1][2][:200], o[-1][2][:300]); bad += 1
            for (step, dry, kc, kr, kt), (_, _, oc, orr, ot) in zip(k, o):
                n += 1; wrong = [] if kc == oc else [f"counts {kc} {oc}"]; x, y = collections.Counter(told(kr, dry)), collections.Counter(told(orr, dry))
                if "1 by" in label: x = collections.Counter({l: c for l, c in x.items() if l in y or not l.startswith("Footprint of ")})
                if x != y: wrong.append(f"report: {sum((x - y).values())} only KiCad {list((x - y).items())[:9 if V else 3]}; {sum((y - x).values())} only ours {list((y - x).items())[:9 if V else 3]}")
                if kt and ot:
                    p, q = board(kt), board(ot); m = [z for z in sorted(set(p) | set(q)) if str(p.get(z)) != str(q.get(z))]
                    if m: wrong.append(f"board: {len(m)} differ: " + "; ".join(f"{z}: KiCad {str(p.get(z))[:300]} ours {str(q.get(z))[:300]}" for z in m[:4 if V else 2]))
                bad += bool(wrong); print(f"{'DIFFERS' if wrong else 'same   '} {label} step {step}{' dry' if dry else ''} ({len(kr)} lines)")
                for w in wrong: print("     " + w)
    # A board of KiCad 9 keeps its format: the groups are stored, and one line says that the variants are not.
    d0 = f"{top}/old"; shutil.copytree(f"{top}/interf_u0", d0) if os.path.isdir(f"{top}/interf_u0") else None
    if os.path.isdir(d0):
        shutil.copy(f"{DEMOS}/interf_u/interf_u.kicad_pcb", d0); k, o = (session((w, d0, "interf_u", 1, 0)) for w in ("kicad", "ours"))
        for (step, dry, _, _, kt), (_, _, says, lines, ot) in zip(k, o):
            n += 1; groups = lambda t: sorted(str([v[0], v[2]]) for c, v in board(t).items() if c != "variants" and len(v) == 3 and isinstance(v[2], list)); stored = sum(l.startswith("Not stored: design variants.") for l in lines)
            good = stored == 1 and (dry or groups(kt) == groups(ot) and "(variant" not in ot); bad += not good; print("same   " if good else "DIFFERS", "KiCad 9 board step", step, "dry" if dry else "", says, stored if good else (stored, groups(kt) if kt else "", groups(ot) if ot else ""))
print(n - bad, "of", n, "the same"); sys.exit(bool(bad))
