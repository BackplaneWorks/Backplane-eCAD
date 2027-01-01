#!/usr/bin/env python3
"""sym/fp upgrade of libraries of other programs against kicad-cli: same exit status, output and files.
usage: foreign_library_diff.py CLI [FOLDER ...]   (default: the demos and QA data of KICAD_SRC)
KICAD_ORACLE_CLI names KiCad. SHOW=1 prints the first difference of each. Random ids count as equal.
Packed files are compared unpacked, as their packing may differ."""
import base64, concurrent.futures, difflib, hashlib, os, re, shutil, subprocess, sys, tempfile
from pathlib import Path

BIN = os.path.abspath(sys.argv[1])
ORACLE = os.environ.get("KICAD_ORACLE_CLI", str(Path.home() / ".backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli"))
SRC = Path(os.environ.get("KICAD_SRC") or Path(__file__).resolve().parents[2] / ".ref/Backplane_KiCad")
SYM = {".lbr", ".schlib", ".intlib", ".olb", ".elibz", ".elibz2", ".epro", ".epro2", ".lia", ".ssl", ".cml", ".kicad_dbl"}
FP = {".lbr", ".pcblib", ".intlib", ".elibz", ".elibz2", ".epro", ".epro2", ".cpa", ".psl", ".mod", ".emp", ".asc", ".pcb"}
UUID = re.compile(r'"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}"')


PACKED = re.compile(r"\(data\s*\|([^|]*)\|\s*\)")


def unpacked(m):
    data = base64.b64decode(re.sub(r"\s", "", m[1]), validate=True)
    r = subprocess.run(["zstd", "-dc"], input=data, capture_output=True)
    return f"(data {hashlib.sha256(r.stdout).hexdigest()} of {len(r.stdout)})" if r.returncode == 0 else "(data broken)" + m[1]


def texts(path):
    if path.is_dir():
        return {f.name: f.read_text(errors="replace") for f in sorted(path.iterdir()) if f.is_file()}
    return {"": path.read_text(errors="replace")} if path.exists() else {}


def one(job):
    lib, kind = job
    got = []
    with tempfile.TemporaryDirectory() as d:
        for name, cli, more in (("a", ORACLE, {}), ("b", BIN, {"BLOOD_KICAD_NO_BRIDGE": "1"})):
            home = Path(d, name)
            home.mkdir()
            src = home / lib.name
            (shutil.copytree if lib.is_dir() else shutil.copy)(lib, src)
            out = home / ("out.kicad_sym" if kind == "sym" else "out.pretty")
            env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home / "cfg"), **more)
            try:
                r = subprocess.run([cli, kind, "upgrade", "-o", str(out), str(src)], capture_output=True, text=True, errors="replace", env=env, cwd=home, timeout=300)
            except subprocess.TimeoutExpired:
                return job, "timeout " + name, ""
            clean = lambda t: UUID.sub('"id"', t.replace(str(home), "~"))
            got.append((r.returncode, clean(r.stdout), clean(r.stderr), {k: PACKED.sub(unpacked, clean(v)) for k, v in texts(out).items()}))
    a, b = got
    if a == b:
        return job, "same", f"exit {a[0]}, {len(a[3])} files"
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
    jobs = [(p, k) for p in found for k, ends in (("sym", SYM), ("fp", FP)) if p.suffix.lower() in ends]
    with concurrent.futures.ThreadPoolExecutor(int(os.environ.get("JOBS", "6"))) as pool:
        rows = list(pool.map(one, jobs))
    for (lib, kind), state, why in rows:
        print(f"{state:8} {kind:3} {lib}  {why}")
    count = lambda s: sum(r[1] == s for r in rows)
    print(f"foreign libraries: {count('same')}/{len(rows)} match kicad-cli, {count('refused')} left to it, {len(rows) - count('same') - count('refused')} differ")
    sys.exit(0 if rows and count("same") == len(rows) else 1)
