#!/usr/bin/env python3
"""Schematics of KiCad 5 and before (`.sch`) against live KiCad: exit code, message and what each `sch` command writes.

usage: old_sch_diff.py CLI [KICAD_SOURCE] [N SEED | options | turns [PART/PARTS]]

Takes KiCad's own QA files, each with its folder, and N copies of them with random edits. With `options` every other
format and option of `sch export` and `sch erc` is compared on those files. With `turns` every symbol of a copy lies as
one of the 81 matrices of -1, 0 and 1 says, most of which shear it; `turns 2/9` takes the second ninth of them. On most
files KiCad divides by zero for the 33 that lay a symbol flat, and there ours only has to end well. The bridge is off.
"""
import collections, itertools, json, os, random, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

KICAD = os.environ.get("KICAD_CLI", os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli"))
CLI = os.path.abspath(sys.argv[1])
SOURCE = Path(sys.argv[2] if len(sys.argv) > 2 else os.environ.get("KICAD_SRC", ".ref/Backplane_KiCad")).resolve()
N, SEED = (int(sys.argv[3]), int(sys.argv[4])) if len(sys.argv) > 4 and not sys.argv[3].startswith("turns") else (0, 1)
OPTIONS = sys.argv[3:4] == ["options"]
TURNS = sys.argv[3:4] == ["turns"]
PART, PARTS = map(int, sys.argv[4].split("/")) if TURNS and len(sys.argv) > 4 else (1, 1)
KINDS = {"netlist": ["export", "netlist"], "xml": ["export", "python-bom"], "bom": ["export", "bom"], "erc": ["erc", "--format", "json", "--severity-all"],
         "svg": ["export", "svg"], "pdf": ["export", "pdf"], "dxf": ["export", "dxf"], "ps": ["export", "ps"], "upgrade": ["upgrade"]}
# How each is compared is what stands before the first space.
PLOTS = {"classic": ["-t", "_builtin_classic"], "bw": ["-b"], "bare": ["-e"], "font": ["--default-font", "KiCad Font"], "hops": ["--draw-hop-over"],
         "page1": ["--pages", "1"], "page2": ["--pages", "2"], "nopage": ["--pages", "77"], "var": ["-D", "TITLE=other"], "variant": ["--variant", "none"]}
if OPTIONS:
    KINDS = {f"netlist {f}": ["export", "netlist", "--format", f] for f in ("kicadxml", "cadstar", "orcadpcb2", "spice", "spicemodel", "pads", "allegro")}
    KINDS["hpgl plain"] = ["export", "hpgl"]
    KINDS["png plain"] = ["export", "png"]
    for f in ("svg", "pdf", "dxf", "ps", "png"):
        for name, more in PLOTS.items(): KINDS[f"{f} {name}"] = ["export", f, *more]
    for f in ("svg", "pdf", "ps"): KINDS[f"{f} noback"] = ["export", f, "-n"]
    for flag in ("property-popups", "hierarchical-links", "metadata"): KINDS[f"pdf {flag}"] = ["export", "pdf", f"--exclude-pdf-{flag}"]
    for name, more in {"grouped": ["--preset", "Grouped By Value"], "tabs": ["--format-preset", "TSV"], "semicolons": ["--format-preset", "Semicolons"],
                       "fields": ["--fields", "Reference,Value,Footprint,${QUANTITY},${ITEM_NUMBER},${DNP}", "--labels", "R,V,F,Q,N,D", "--group-by", "Value,Footprint"],
                       "down": ["--sort-field", "Value", "--sort-asc", "false"], "filter": ["--filter", "R*"], "all": ["--filter", "1", "--filter-scope", "all"],
                       "marks": ["--field-delimiter", ";", "--string-delimiter", "'", "--ref-delimiter", " ", "--ref-range-delimiter", ""],
                       "bom": ["--exclude-dnp", "--keep-tabs", "--keep-line-breaks", "--include-byte-order-mark"]}.items(): KINDS[f"bom {name}"] = ["export", "bom", *more]
    for name, more in {"errors": ["--severity-error"], "warnings": ["--severity-warning"], "excluded": ["--severity-exclusions"], "inch": ["--severity-all", "--units", "in"],
                       "mils": ["--severity-all", "--units", "mils"], "code": ["--severity-all", "--exit-code-violations"]}.items():
        KINDS[f"erc {name}"] = ["erc", "--format", "json", *more]
    KINDS["report plain"] = ["erc", "--severity-all"]
KINDS = {k: v for k, v in KINDS.items() if {k, k.split(" ")[0]} & set(os.environ.get("ONLY", ",".join(KINDS)).split(","))}
SAID = ("Failed to load schematic", "Error saving schematic file", "does not exist")
KEEP = {".sch", ".lib", ".dcm", ".kicad_pro", ".pro", ".kicad_sym"}

def plain(data):
    t = data.decode("utf-8", "replace").replace("\r\n", "\n")
    t = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:[+-]\d{4}|Z)?", "TIME", t)
    t = re.sub(r"(?m)^%%CreationDate.*$|^/(?:CreationDate|ModDate).*$", "", t)
    # Ids KiCad draws at random are named by where they first stand.
    seen = {}
    return re.sub(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}",
                  lambda m: m[0] if m[0].startswith("00000000-0000-0000-0000-") else seen.setdefault(m[0], f"id{len(seen)}"), t)

def painted(t):
    """What a PostScript page draws, in order. KiCad picks a colour again that is already picked."""
    from ps_diff import drawn, flat
    head, body = drawn(t)
    return head + "\n" + "\n".join(flat(i).replace("\n", " ") for i in body)

def entities(t):
    """The DXF records without their handles."""
    out, lines = [], t[t.index("ENTITIES"):].split("\n")[1:]
    for i in range(0, len(lines) - 1, 2):
        code, v = lines[i].strip(), lines[i + 1].strip()
        if code in ("5", "330"): continue
        if code == "0": out.append(v)
        elif out:
            out[-1] += f" {code}:{round(float(v), 7) + 0.0 if 10 <= int(code) <= 59 else v}"
    # Their order is that of the drawing, which the SVG shows.
    return "\n".join(sorted(out[:out.index("ENDSEC")]))

def findings(t):
    """KiCad writes the findings, and the items of one, in an order that changes from run to run."""
    d = json.loads(t)
    for s in d["sheets"]:
        for v in s["violations"]: v["items"].sort(key=lambda i: json.dumps(i, sort_keys=True))
        s["violations"].sort(key=lambda v: json.dumps(v, sort_keys=True))
    return json.dumps(d, indent=1, sort_keys=True)

def report(t):
    """The findings of an ERC report, those of a sheet and the items of one in any order."""
    # Which of several labels with one name this is about, and so on which sheet, changes from run to run of KiCad. Here
    # they are only counted; the JSON comparison looks at them.
    t, labels = re.subn(r"(?m)^\[same_local_global_label\].*\n(?:    .*\n)*", "", t)
    out = [f"{labels} labels\n"]
    for sheet in re.split(r"(?m)^(?=\*{5} Sheet )", t):
        head, *found = re.split(r"(?m)^(?=\[)", sheet)
        tail = ""
        if found:
            found[-1], *rest = re.split(r"(?m)^(?= \*\* )", found[-1], maxsplit=1)
            tail = "".join(rest)
        out.append(head + "".join(sorted("\n".join([*b.split("\n")[:2], *sorted(x for x in b.split("\n")[2:] if x.strip())]) + "\n" for b in found)) + tail)
    return "".join(out)

def pdf_text(data):
    import zlib
    out = []
    for m in re.finditer(rb"(?<!end)stream\r?\n", data):
        # The packed bytes can end in a line break themselves, so they say where they end.
        try: out.append(zlib.decompressobj().decompress(data[m.end():]))
        except zlib.error: pass
    # Pages, without the letters of the stroke font, which stand in an order of their own.
    return b"\n".join(operators(o) for o in out if not re.search(rb" d1\b|begincmap", o))

def operators(page):
    """One a line, each that paints with the colour, width and dash it uses."""
    lines, args, now, kept = [], [], {b"d": b"[] 0 d"}, []
    for w in re.findall(rb"\((?:[^()\\]|\\.)*\)|\[[^\]]*\]|\S+", page, re.S):
        args.append(w)
        if not re.fullmatch(rb"[A-Za-z*'\"]+", w): continue
        line, args = b" ".join(args), []
        if w == b"q": kept.append(dict(now))
        if w == b"Q" and kept: now = kept.pop()
        if w in (b"rg", b"RG", b"w", b"d", b"J", b"j"): now[w] = line; continue
        uses = {b"S": (b"RG", b"w", b"d", b"J", b"j"), b"f": (b"rg",), b"f*": (b"rg",)}.get(w, now if w in (b"B", b"B*", b"b", b"b*", b"s", b"Tj", b"TJ") else ())
        lines.append(b" ".join([line, *(now.get(k, b"-") for k in sorted(uses))]))
    return b"\n".join(lines + args)

def run(exe, folder, name, kind, tmp):
    """What the command says and writes, in a folder with the same name for both programs."""
    home = Path(tempfile.mkdtemp(dir=tmp)); work = home / "w"
    shutil.copytree(folder, work)
    out = home / "out"
    args = [exe, "sch", *KINDS.get(kind, ["export", "netlist"])] + ([] if kind == "upgrade" else ["-o", str(out)]) + [name]
    # The default S-expression netlist and JSON ERC diagnostics escape Windows path separators.
    # XML and Allegro write the native source path literally.
    escape_path = kind == "netlist"
    kind = kind.split(" ")[0]
    env = {**os.environ, "BLOOD_KICAD_NO_BRIDGE": "1", "KICAD_CONFIG_HOME": str(home / "cfg"),
           # Else ours may find another KiCad on this machine.
           "KICAD_STOCK_DATA_HOME": os.environ.get("KICAD_STOCK_DATA_HOME") or str(Path(KICAD).resolve().parent.parent / "share/kicad")}
    # KiCad's own library tables, as it makes them at its first start.
    if (Path(tmp) / "cfg").is_dir(): shutil.copytree(Path(tmp) / "cfg", home / "cfg")
    try: p = subprocess.run(args, cwd=work, env=env, capture_output=True, timeout=90)
    except subprocess.TimeoutExpired:
        shutil.rmtree(home); return ("time", "", {})
    text = (p.stdout + p.stderr).decode("utf-8", "replace")
    files = {}
    for f in ([out] if out.is_file() else sorted(out.rglob("*")) if out.is_dir() else []):
        if f.is_file():
            data = pdf_text(f.read_bytes()) if kind == "pdf" else f.read_bytes()
            # ERC expands KIPRJMOD to the temporary project directory, using
            # native or forward slashes. Keep the library path after it intact.
            root = work if kind == "erc" else home
            base = str(root).encode()
            if escape_path or kind == "erc":
                base = base.replace(b"\\", b"\\\\")
            # Sheetfile uses forward slashes even when design/source uses native separators.
            files[f.name] = data.hex() if kind == "png" else plain(data.replace(base, b"HOME").replace(root.as_posix().encode(), b"HOME"))
    if kind == "erc" and files: files = {k: findings(v) for k, v in files.items()}
    if kind == "report": files = {k: report(v) for k, v in files.items()}
    if kind in ("ps", "dxf"): files = {k: (painted if kind == "ps" else entities)(v) for k, v in files.items()}
    shutil.rmtree(home)
    # KiCad exits with -1 on some unreadable legacy files. Windows
    # exposes the unsigned DWORD, POSIX only its low byte.
    code = 255 if os.name == "nt" and exe == KICAD and p.returncode == 0xffffffff else p.returncode
    return (code, next((s for s in SAID if s in text), ""), files)

def told(files):
    return collections.Counter((s.get("path"), json.dumps({k: v for k, v in x.items() if k != "items"}, sort_keys=True), json.dumps([(i["description"], i["pos"]) for i in x["items"]]))
                               for t in files.values() for s in json.loads(t)["sheets"] for x in s["violations"])

def as_one_of_kicads(a, b, folder, name, tmp, kind="erc"):
    """Which of several labels or pins a finding is about changes from run to run of KiCad: ours must have each finding
    that all runs have, none that no run has, and as many."""
    if a[:2] != b[:2] or a[0] not in (0, 5) or not a[2] or a[2].keys() != b[2].keys():
        return False

    def counts(items):
        totals = collections.Counter()
        for (sheet, rule, _), n in items.items():
            # KiCad attaches this cross-sheet warning to whichever global
            # label got the lowest random UUID. Count it project-wide, but
            # still require its exact sheet and both locations in a real run.
            if json.loads(rule)["type"] == "same_local_global_label":
                sheet = None
            totals[sheet, rule] += n
        return totals

    ours = told(b[2])
    every = some = told(a[2])
    if counts(ours) != counts(every):
        return False
    # A particular pair of repeated labels can be rare on flat_hierarchy.
    # Preserve exact item coordinates and multiplicities across the sample.
    for _ in range(160):
        if not every - ours and not ours - some:
            return True
        sample = run(KICAD, folder, name, kind, tmp)
        if sample[:2] != a[:2] or sample[2].keys() != a[2].keys():
            return False
        observed = told(sample[2])
        every = every & observed
        some = some | observed
    return not every - ours and not ours - some

def edited(folder, name, seed, tmp):
    """A copy with some of its numbers, words or lines changed."""
    r = random.Random(seed)
    to = Path(tempfile.mkdtemp(dir=tmp)) / folder.name
    shutil.copytree(folder, to)
    all_of = sorted(f for f in to.iterdir() if f.suffix in (".sch", ".lib"))
    for _ in range(r.randint(1, 3)):
        f = to / name if r.random() < 0.7 else r.choice(all_of)
        lines = f.read_bytes().split(b"\n")
        at = r.randrange(len(lines)); how = r.random()
        if how < 0.6:
            words = lines[at].split(b" ")
            i = r.randrange(len(words)); w = words[i]
            if re.fullmatch(rb"-?\d+", w): words[i] = str(r.choice([0, 1, -1, 2, 3, int(w) + r.choice([-50, 50, 1, 100]), -int(w)])).encode()
            elif w: words[i] = r.choice([w + b"x", w[:-1], b"~", w.upper(), b"H", b"V", b"C", b"L", b'""', "é".encode()])
            lines[at] = b" ".join(words)
        elif how < 0.75: del lines[at]
        elif how < 0.9: lines.insert(at, lines[at])
        else:
            to_ = r.randrange(len(lines)); lines[at], lines[to_] = lines[to_], lines[at]
        f.write_bytes(b"\n".join(lines))
    return to

def turned(folder, turn, tmp):
    """A copy with every symbol turned by one matrix."""
    to = Path(tempfile.mkdtemp(dir=tmp)) / folder.name
    shutil.copytree(folder, to)
    for f in to.glob("*.sch"):
        f.write_bytes(re.sub(rb"(?m)^(\t[ \t]*)-?[01] +-?[01] +-?[01] +-?[01][ \t]*\r?$", lambda m: m[1] + " ".join(map(str, turn)).encode(), f.read_bytes()))
    return to

def main():
    found = [f for d in ("qa", "demos") for f in sorted((SOURCE / d).rglob("*.sch")) if f.is_file() and f.read_bytes()[:26].lower().startswith(b"eeschema schematic file")]
    count = collections.Counter()
    with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as tmp, ThreadPoolExecutor(int(os.environ.get("JOBS", 10))) as pool:
        clean = []
        for i, f in enumerate(found):
            to = Path(tmp) / f"s{i}" / f.parent.name
            to.mkdir(parents=True)
            for g in f.parent.iterdir():
                if g.is_file() and (g.suffix in KEEP or g.name == "sym-lib-table"): shutil.copyfile(g, to / g.name)
            clean.append((to, f.name))
        subprocess.run([KICAD, "sch", "erc", "-o", os.devnull, clean[0][1]], cwd=clean[0][0], env={**os.environ, "KICAD_CONFIG_HOME": f"{tmp}/cfg"}, capture_output=True)
        r = random.Random(SEED)
        good = [c for c, a in zip(clean, pool.map(lambda c: run(KICAD, *c, "opens", tmp), clean)) if a[0] == 0] if N or OPTIONS or TURNS else clean
        # What KiCad does not open it opens with no option either.
        cases = [(to, n, k, "") for to, n in good for k in KINDS] if not N else []
        if TURNS:
            cases = []
            for turn in list(itertools.product((-1, 0, 1), repeat=4))[PART - 1::PARTS]:
                for to, n in good:
                    copy = turned(to, turn, tmp)
                    cases += [(copy, n, k, f" turned {turn}") for k in KINDS]
        for i in range(N):
            to, n = r.choice(good)
            cases.append((edited(to, n, SEED + i, tmp), n, r.choice(list(KINDS)), f" edit {SEED + i}"))
        def one(c):
            a, b = [run(e, c[0], c[1], c[2], tmp) for e in (KICAD, CLI)]
            if a == b or c[2].split(" ")[0] == "erc" and as_one_of_kicads(a, b, c[0], c[1], tmp, c[2]): return a[:2], b[:2], [], "", "same"
            # Which of several pins that count alike comes first can change from run to run of KiCad.
            if a[:2] == b[:2] and any(run(KICAD, c[0], c[1], c[2], tmp) == b for _ in range(12)): return a[:2], b[:2], [], "", "same as another run"
            where = [f for f in sorted({*a[2], *b[2]}) if a[2].get(f) != b[2].get(f)]
            lines = ""
            if os.environ.get("SHOW") and where:
                import difflib
                d = list(difflib.unified_diff(*((x[2].get(where[0], "")).splitlines() for x in (a, b)), "kicad", "ours", n=0, lineterm=""))
                lines = "\n".join(l[:200] for l in d[:int(os.environ["SHOW"])])
            return a[:2], b[:2], where, lines, ""
        for (to, n, k, more), (a, b, where, lines, same) in zip(cases, pool.map(one, cases)):
            what = same if same else "KiCad crashes" if a[0] in (255, "time") or isinstance(a[0], int) and a[0] < 0 else "left" if b[0] == 2 and not b[1] else "differs"
            if TURNS and what == "KiCad crashes" and b[0] != (2 if k == "upgrade" else 0): what = "ours fails too"
            count[k, what] += 1
            if what not in ("same", "same as another run", "KiCad crashes"):
                print(f"{what}: {to.name}/{n} {k}{more}: {a} {b} {where[:3]}", flush=True)
                if lines: print(lines)
    for k in KINDS: print(k, dict((w, n) for (q, w), n in sorted(count.items()) if q == k))
    sys.exit(any(w in ("differs", "left", "ours fails too") for _, w in count))

if __name__ == "__main__": main()
