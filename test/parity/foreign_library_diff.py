#!/usr/bin/env python3
"""sym/fp upgrade of libraries of other programs against kicad-cli: same exit status, output and files.
usage: foreign_library_diff.py CLI [FOLDER ...]   (default: the demos and QA data of KICAD_SRC)
KICAD_ORACLE_CLI names KiCad. SHOW=1 prints the first difference of each. Random ids and the time of day count as equal.
Packed files are compared unpacked, as their packing may differ.
One difference is on purpose: KiCad numbers the copper layers of an Eagle library in the order the file lists them, and so
puts bottom copper on an inner layer where Bottom is not listed last. Ours go by Eagle's numbers. For such a library KiCad
gets a copy with the copper layers listed in order, which ours must equal, and what it makes of the library as it is may
differ from that in nothing but layer names and the order of a footprint's items, which KiCad writes layer by layer."""
import base64, concurrent.futures, difflib, hashlib, os, re, shutil, subprocess, sys, tempfile
from pathlib import Path

BIN = os.path.abspath(sys.argv[1])
ORACLE = os.environ.get("KICAD_ORACLE_CLI", str(Path.home() / ".backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli"))
SRC = Path(os.environ.get("KICAD_SRC") or Path(__file__).resolve().parents[2] / ".ref/Backplane_KiCad")
SYM = {".json", ".zip", ".cpa", ".lbr", ".schlib", ".intlib", ".olb", ".elibz", ".elibz2", ".epro", ".epro2", ".lia", ".txt2", ".ssl", ".cml", ".kicad_dbl"}
FP = {".json", ".zip", ".lia", ".lbr", ".pcblib", ".intlib", ".elibz", ".elibz2", ".epro", ".epro2", ".cpa", ".psl", ".mod", ".emp", ".asc", ".pcb"}
UUID = re.compile(r'"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}"')


CLOCK = re.compile(r"^\d{1,2}:\d\d:\d\d(?:[ \u202f][AP]M)?: ", re.M)
PACKED = re.compile(r"\(data\s*\|([^|]*)\|\s*\)")


def unpacked(m):
    data = base64.b64decode(re.sub(r"\s", "", m[1]), validate=True)
    r = subprocess.run(["zstd", "-dc"], input=data, capture_output=True)
    return f"(data {hashlib.sha256(r.stdout).hexdigest()} of {len(r.stdout)})" if r.returncode == 0 else "(data broken)" + m[1]


def texts(path):
    if path.is_dir():
        return {f.name: f.read_text(errors="replace") for f in sorted(path.iterdir()) if f.is_file()}
    return {"": path.read_text(errors="replace")} if path.exists() else {}


COPPER = re.compile(rb'<layer number="(\d|1[0-6])" [^>]*>')
ON = re.compile(r'\(layers? [^()]*\)')


def in_any_order(text):
    """KiCad writes the pictures of a footprint that are on one layer, and its groups, in the order of their random ids."""
    for kind in ("image", "group"):
        one = rf"\n\t\t\({kind}\b.*\n(?:\t\t\t.*\n)+?\t\t\)"
        text = re.sub(f"(?:{one})+", lambda m: "".join(sorted(re.findall(one, m[0]))), text)
    # So are pads with one number in one place.
    pad = r"\n\t\t\(pad (\"[^\n]*?\") [^\n]*\n\t\t\t\(at (\S+ [^\s)]+)[^\n]*\n(?:\t\t\t.*\n)+?\t\t\)"
    rows = list(re.finditer(pad, text))
    out, at, i = [], 0, 0
    while i < len(rows):
        k = i + 1
        while k < len(rows) and rows[k].start() == rows[k - 1].end() and rows[k].groups() == rows[i].groups():
            k += 1
        out += [text[at:rows[i].start()], *sorted(r[0] for r in rows[i:k])]
        at, i = rows[k - 1].end(), k
    return "".join(out) + text[at:]


def bare(result):
    """A conversion without layer names, the items of each footprint sorted."""
    items = lambda text: sorted(re.split(r"\n(?=\t\t\()", ON.sub("(layer)", text).removesuffix("\n\t)\n)\n")))
    return result[:3], {k: items(v) for k, v in result[3].items()}


def in_order(lib):
    """An Eagle library with its copper layers listed by number, or None where they are."""
    if lib.suffix.lower() != ".lbr":
        return None
    data = lib.read_bytes()
    rows = [m for m in COPPER.finditer(data) if int(m[1]) > 0]
    put = sorted(rows, key=lambda m: int(m[1]))
    if rows == put:
        return None
    out, at = [], 0
    for m, n in zip(rows, put):
        out += [data[at:m.start()], n[0]]
        at = m.end()
    return b"".join(out) + data[at:]


def crashed(code):
    """subprocess reports Unix signals as negative and Windows access violations as unsigned."""
    return code < 0 or code == 0xC0000005


def one(job):
    lib, kind = job
    got = []
    ordered = in_order(lib) if kind == "fp" else None
    with tempfile.TemporaryDirectory() as d:
        for name, cli, more in (("a", ORACLE, {}), ("b", BIN, {"BLOOD_KICAD_NO_BRIDGE": "1"}), *([("raw", ORACLE, {})] if ordered else [])):
            home = Path(d, name)
            home.mkdir()
            src = home / lib.name
            (shutil.copytree if lib.is_dir() else shutil.copy)(lib, src)
            # A component of Easy-PC's has its symbols in libraries beside it.
            for p in lib.parent.iterdir() if lib.suffix.lower() == ".cml" else ():
                if p.is_file() and p != lib: shutil.copy(p, home)
            if ordered and name == "a":
                src.write_bytes(ordered)
            out = home / ("out.kicad_sym" if kind == "sym" else "out.pretty")
            env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home / "cfg"), **more)
            try:
                r = subprocess.run([cli, kind, "upgrade", "-o", str(out), str(src)], capture_output=True, text=True, errors="replace", env=env, cwd=home, timeout=300)
            except subprocess.TimeoutExpired:
                return job, "timeout " + name, ""
            clean = lambda t: CLOCK.sub("", UUID.sub('"id"', t.replace(str(home), "~")))
            got.append((r.returncode, clean(r.stdout), clean(r.stderr), {k: in_any_order(PACKED.sub(unpacked, clean(v))) for k, v in texts(out).items()}))
    a, b = got[:2]
    if ordered:
        if bare(got[2]) != bare(a):
            return job, "differs", "KiCad has more than layer names and item order otherwise with the copper layers in order"
    if crashed(b[0]):
        return job, "differs", f"our converter crashed, exit {b[0]}"
    if a == b:
        return job, "same", f"exit {a[0]}, {len(a[3])} files" + (", copper layers put in order for KiCad" if ordered else "")
    if crashed(a[0]) and b[0] in (0, 2) and "unsupported" not in b[2] and "bridge" not in b[2].lower():
        reason = f"signal {-a[0]}" if a[0] < 0 else "access violation (0xC0000005)"
        if lib.suffix.lower() == ".psl":
            # KiCad frees every footprint of Easy-PC's twice, the second time when all are written: those must be equal.
            bad = [k for k in a[3] if a[3][k] != b[3].get(k)]
            if not bad: return job, "crash", f"KiCad ends with {reason}, its {len(a[3])} files are like ours, of {len(b[3])}"
            why = f"{len(bad)} of {len(a[3])} files, KiCad ends with {reason}"
            if os.environ.get("SHOW"): why += "\n" + "\n".join(itertools_head(difflib.unified_diff(a[3][bad[0]].splitlines(), b[3].get(bad[0], "").splitlines(), "KiCad", "ours", lineterm="", n=2)))
            return job, "differs", why
        return job, "crash", f"KiCad ends with {reason}, ours with exit {b[0]}"
    if "unsupported" in b[2] or "bridge" in b[2].lower():
        return job, "refused", f"KiCad exit {a[0]}, {sum(map(len, a[3].values()))} bytes in {len(a[3])} files; ours: {b[2].strip()[:160]}"
    why = f"exit {a[0]}/{b[0]}" if a[0] != b[0] else f"files {len(a[3])}/{len(b[3])}" if a[3].keys() != b[3].keys() else ""
    if not why:
        bad = [k for k in a[3] if a[3][k] != b[3][k]]
        x, y = (a[3][bad[0]], b[3][bad[0]]) if bad else (a[1] + a[2], b[1] + b[2])
        why = f"{len(bad)} of {len(a[3])} files" if bad else "messages"
        if os.environ.get("SHOW"):
            why += "\n" + "\n".join(itertools_head(difflib.unified_diff(x.splitlines(), y.splitlines(), "KiCad", "ours", lineterm="", n=2)))
    return job, "differs", why


def itertools_head(rows, most=40):
    return [r for _, r in zip(range(most), rows)]


if __name__ == "__main__":
    roots = [Path(p) for p in sys.argv[2:]] or [SRC / "demos", SRC / "qa/data"]
    found = sorted(p for r in roots for p in ([r] if r.is_file() else r.rglob("*")) if p.is_file())
    # Libraries that are folders: of gEDA footprints and of Sprint Layout macros, the topmost one of each.
    folders = {p.parent for p in found if p.suffix.lower() in (".fp", ".lmk")}
    folders = sorted(p for p in folders if not folders & set(p.parents))
    jobs = [(p, "fp") for p in folders] + [(p, k) for p in found for k, ends in (("sym", SYM), ("fp", FP)) if p.suffix.lower() in ends]
    with concurrent.futures.ThreadPoolExecutor(int(os.environ.get("JOBS", "6"))) as pool:
        rows = list(pool.map(one, jobs))
    for (lib, kind), state, why in rows:
        print(f"{state:8} {kind:3} {lib}  {why}")
    count = lambda s: sum(r[1] == s for r in rows)
    print(f"foreign libraries: {count('same')}/{len(rows)} match kicad-cli, {count('refused')} left to it, {count('crash')} crash it, {len(rows) - count('same') - count('refused') - count('crash')} differ")
    sys.exit(0 if rows and count("same") + count("crash") == len(rows) else 1)
