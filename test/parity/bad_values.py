#!/usr/bin/env python3
"""Every option of every command that takes a value, given wrong ones on files that are there, against KiCad: exit code, messages and the names of the files written.

usage: bad_values.py CLI [WORD ...] [-v] [--keep FILE]
Only commands with all WORDs in their name. --keep saves KiCad's answers in FILE and uses those that are there. P is how many run at once.
usage_diff.py asks what is said before a command starts; here it runs. What is inside the files is for the other comparisons.
"""
import json, os, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

KICAD = Path(os.environ.get("KICAD_CLI") or Path.home() / ".backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli")
ROOT = Path(__file__).resolve().parents[2]
SRC = next(p for p in (Path(os.environ.get("KICAD_SRC", "/nonexistent")), ROOT / ".ref/Backplane_KiCad", ROOT.parents[1] / ".ref/Backplane_KiCad") if p.is_dir())
QA = SRC / "qa/data"
TMP = os.environ.get("BP_TMP") or None
ENV = {k: v for k, v in os.environ.items() if not k.startswith("BLOOD_KICAD")} | {"BLOOD_KICAD_NO_BRIDGE": "1", "KICAD_STOCK_DATA_HOME": str(KICAD.parents[1] / "share/kicad")}
WORDS, NUMBERS = ["zz", "", "ALL"], ["0", "-1", "99999", "3.7"]
# What a command needs besides its file, and commands that wait, open a window, or have a comparison of this kind of their own.
NEEDS = {"pcb export svg": ["-l", "F.Cu"], "pcb export pdf": ["-l", "F.Cu"], "pcb export dxf": ["-l", "F.Cu"], "pcb export ps": ["-l", "F.Cu"], "pcb export png": ["-l", "F.Cu"], "pcb export gerber": ["-l", "F.Cu"]}
LEFT = {"api-server", "mergetool", "version", "pcb export drill", "pcb export ps", "sch export ps"}


def ask(cli, args, cwd, tmp):
    try:
        r = subprocess.run([cli, *args], cwd=cwd, capture_output=True, timeout=90, env=ENV | {"TMPDIR": str(tmp)})
        return r.returncode, r.stdout.decode("utf-8", "replace"), r.stderr.decode("utf-8", "replace")
    except subprocess.TimeoutExpired:
        return "timeout", "", ""


def leaves():
    out, level = {}, [()]
    with ThreadPoolExecutor(6) as pool:
        while level:
            below = []
            for c, (_, text, _) in zip(level, pool.map(lambda c: ask(KICAD, [*c, "--help"], "/", tempfile.gettempdir()), level)):
                if "\nSubcommands:\n" in text: below += [(*c, m) for m in re.findall(r"^  (\S+)", text.split("\nSubcommands:\n")[1], re.M)]
                else: out[" ".join(c)] = text
            level = below
    return out


def files(where):
    """A board with its schematic, a sheet library, a footprint library."""
    for f in (QA / "pcbnew/variant_test").glob("variant_test.*"): shutil.copy(f, where)
    shutil.copy(next((KICAD.parents[1] / "share/kicad/template").glob("sym-lib-table")), where / "table")
    (where / "one.pretty").mkdir()
    for f in sorted((KICAD.parents[1] / "share/kicad/footprints/Fiducial.pretty").glob("*.kicad_mod"))[:2]: shutil.copy(f, where / "one.pretty")
    lib = '(kicad_symbol_lib (version 20241209) (generator "x") (generator_version "9.0") (symbol "A" (pin_names (offset 0)) (exclude_from_sim no) (in_bom yes) (on_board yes) (property "Reference" "U" (at 0 0 0) (effects (font (size 1.27 1.27)))) (property "Value" "A" (at 0 0 0) (effects (font (size 1.27 1.27)))) (symbol "A_1_1" (rectangle (start -2 2) (end 2 -2) (stroke (width 0) (type default)) (fill (type none))))))\n'
    (where / "one.kicad_sym").write_text(lib)


def source(cmd):
    first = cmd.split()[0]
    return {"pcb": ["variant_test.kicad_pcb"], "sch": ["variant_test.kicad_sch"], "sym": ["one.kicad_sym"], "fp": ["one.pretty"]}.get(first)


def cases(all):
    for cmd, text in all.items():
        base = source(cmd)
        if base is None or cmd in LEFT: continue
        c, need = cmd.split(), NEEDS.get(cmd, [])
        yield cmd, [*c, *need, *base]
        yield cmd, [*c, *need, "missing" + Path(base[0]).suffix]
        yield cmd, [*c, *need, "table"]
        has_out = "--output" in text
        if has_out:
            for o in ("blocked/x", "blocked", "new/deep/x", ".", "${NOPE}/x"): yield cmd, [*c, *need, "-o", o, *base]
        lines = re.findall(r"^  ((?:-{1,2}[\w-]+, )*-{1,2}[\w-]+) +(.*(?:\n {20,}.*)*)", text, re.M)
        for names, about in lines:
            if "[nargs=0..1]" not in about and "nargs" not in about: continue
            o = names.split(", ")[-1]
            if o in ("--output", "--help") or f"{o} " not in text.split("\n\n")[0] + " ": continue
            keep = [] if o == "--layers" else need
            # KiCad 17.4 falls over any value for it, true and false as well.
            if o == "--sort-asc": continue
            yield cmd, [*c, *keep, *base, o]
            for v in WORDS + NUMBERS: yield cmd, [*c, *keep, *([f"{o}={v}"] if v in ("-1", "ALL") else [o, v]), *base]


def clean(s, d):
    s = s.replace(str(d), "DIR").replace("/private", "")
    # KiCad puts the time of day before what its toolkit says; ours is without it.
    s = re.sub(r"^\d\d:\d\d:\d\d( [AP]M)?: ", "", s, flags=re.M)
    s = re.sub(r"\b\d+\.\d+ s\b", "TIME s", s)
    s = re.sub(r"kicad-save-\d+-\d+", "kicad-save", s)
    return re.sub(r"\d{4}-\d\d-\d\d[T ]", "DAY ", s)


def one(cli, args):
    with tempfile.TemporaryDirectory(dir=TMP, prefix="bad-") as t:
        d, tmp = Path(t).resolve() / "d", Path(t).resolve() / "tmp"
        d.mkdir(), tmp.mkdir()
        files(d)
        (d / "blocked").write_text("a file")
        before = {p: p.stat().st_mtime_ns for p in d.rglob("*")}
        rc, out, err = ask(cli, args, d, tmp)
        made = sorted(str(p.relative_to(d)) + ("/" if p.is_dir() else "" if p.stat().st_size else " (empty)") for p in d.rglob("*") if p not in before or not p.is_dir() and p.stat().st_mtime_ns != before[p])
        return [rc, clean(out, d), clean(err, d), [m for m in made if not m.endswith((".kicad_prl", ".lck"))]]


def main():
    args = sys.argv[1:]
    keep = Path(args.pop(args.index("--keep") + 1)) if "--keep" in args else None
    loud = "-v" in args
    cli, *words = [a for a in args if a not in ("-v", "--keep")]
    cli = str(Path(cli).resolve())
    todo = [(c, a) for c, a in cases({c: t for c, t in leaves().items() if all(w in c for w in words)})]
    kept = json.loads(keep.read_text()) if keep and keep.exists() else {}
    count, shown = {}, 0
    with ThreadPoolExecutor(int(os.environ.get("P", "4"))) as pool:
        new = [a for _, a in todo if "\t".join(a) not in kept]
        for i in range(0, len(new), 100):
            kept.update(zip(("\t".join(a) for a in new[i:i + 100]), pool.map(lambda a: one(KICAD, a), new[i:i + 100])))
            if keep: keep.write_text(json.dumps(kept))
        for (cmd, a), got in zip(todo, pool.map(lambda x: one(cli, x[1]), todo)):
            want = kept["\t".join(a)]
            off = [n for n, w, g in zip(("exit", "stdout", "stderr", "files"), want, got) if w != g]
            count.setdefault(cmd, [0, 0])[bool(off)] += 1
            if off:
                shown += 1
                print("DIFF", " ".join(x or "''" for x in a), "".join(f"\n   {n}: KiCad {want[i]!r:.300}\n   {' ' * len(n)}  ours  {got[i]!r:.300}" for i, n in enumerate(("exit", "stdout", "stderr", "files")) if n in off), flush=True)
            elif loud: print("same", " ".join(x or "''" for x in a), want[0])
    for cmd, (same, off) in count.items(): print(f"{cmd}: {same} same, {off} different")
    print(f"{len(todo) - shown} of {len(todo)} the same")
    sys.exit(shown > 0)


if __name__ == "__main__": main()
