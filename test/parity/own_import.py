#!/usr/bin/env python3
"""`pcb import` of boards already in KiCad's format against KiCad: exit code, messages, the report and the saved board.

usage: own_import.py CLI [BOARD.kicad_pcb ...] [--keep DIR]
Without boards: all of KiCad's demos and test data up to 20 MB, then the options and damaged files on a small one.
Ids KiCad draws at random are left out, and the order of lines where only those decide it ("same but for ids").
--keep saves KiCad's answers in DIR and uses those that are there. P is how many run at once.
"""
import hashlib, json, os, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

KICAD = Path(os.environ.get("KICAD_CLI") or Path.home() / ".backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli")
ROOT = Path(__file__).resolve().parents[2]
SRC = next(p for p in (Path(os.environ.get("KICAD_SRC", "/nonexistent")), ROOT / ".ref/Backplane_KiCad", ROOT.parents[1] / ".ref/Backplane_KiCad") if p.is_dir())
ENV = {k: v for k, v in os.environ.items() if not k.startswith("BLOOD_KICAD")} | {"BLOOD_KICAD_NO_BRIDGE": "1"}
UUID = re.compile(rb"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}")
SMALL = SRC / "qa/data/pcbnew/variant_test/variant_test.kicad_pcb"


def said(s, d):
    s = re.sub(r"(?m)^\d\d:\d\d:\d\d( [AP]M)?: ", "", s.replace(str(d), "DIR"))
    return re.sub(r"kicad-save-\d+-\d+", "kicad-save", s)


def run(cli, board, args, prepare=None):
    with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP"), prefix="own-") as t:
        d = Path(t).resolve() / "d"
        d.mkdir()
        name = "in.kicad_pcb"
        shutil.copy(board, d / name)
        if board.with_suffix(".kicad_pro").exists(): shutil.copy(board.with_suffix(".kicad_pro"), d / "in.kicad_pro")
        if prepare: name = prepare(d) or name
        before = {p: p.read_bytes() for p in d.rglob("*") if p.is_file()}
        try: r = subprocess.run([cli, "pcb", "import", *args, name], cwd=d, env=ENV, capture_output=True, timeout=280)
        except subprocess.TimeoutExpired: return ["timeout", "", "", {}]
        made = {str(p.relative_to(d)): p.read_bytes() for p in d.rglob("*") if p.is_file() and p.read_bytes() != before.get(p) and not p.name.endswith((".kicad_prl", ".lck"))}
        out = {}
        for n, b in sorted(made.items()):
            loose = b"\n".join(sorted(UUID.sub(b"UUID", b).split(b"\n")))
            out[n] = [hashlib.sha256(b).hexdigest(), hashlib.sha256(loose).hexdigest()]
        return [r.returncode, said(r.stdout.decode("utf-8", "replace"), d), said(r.stderr.decode("utf-8", "replace"), d), out]


def changed(edit, name="in.kicad_pcb"):
    def go(d):
        b = (d / "in.kicad_pcb").read_bytes()
        (d / name).write_bytes(edit(b))
        return name
    return go


def with_file(name, text):
    def go(d): (d / name).write_text(text)
    return go


def folder(name, inside=False):
    def go(d):
        (d / name).mkdir()
        if inside: (d / name / "f").write_text("x")
    return go


OPTIONS = {
    "in place": ([], None), "out": (["-o", "o.kicad_pcb"], None), "json": (["-o", "o.kicad_pcb", "--report-format", "json"], None), "text": (["-o", "o.kicad_pcb", "--report-format", "text"], None),
    "json file": (["-o", "o.kicad_pcb", "--report-format", "json", "--report-file", "r.json"], None), "text file": (["-o", "o.kicad_pcb", "--report-format", "text", "--report-file", "r.txt"], None),
    "file without report": (["-o", "o.kicad_pcb", "--report-file", "r.txt"], None), "format last": (["--format"], None), "no such format": (["--format", "zz"], None), "no such report": (["--report-format", "zz"], None),
    "map": (["-o", "o.kicad_pcb", "--layer-map", "m.json", "--report-format", "json"], with_file("m.json", '{"F.Cu": "B.Cu", "Nope": "x"}')), "map gone": (["--layer-map", "m.json"], None), "map folder": (["--layer-map", "m"], folder("m")),
    "map no names": (["--layer-map", "m.json"], with_file("m.json", '{"F.Cu": 1}')), "map list": (["--layer-map", "m.json"], with_file("m.json", "[]")),
    "capitals": ([], changed(lambda b: b, "X.KICAD_PCB")), "other ending": ([], changed(lambda b: b, "x.brd")), "other ending 2": ([], changed(lambda b: b, "x.txt")), "no ending": ([], changed(lambda b: b, "x")),
    "blanks first": (["-o", "o.kicad_pcb"], changed(lambda b: b" \n\t" + b)), "comment first": (["-o", "o.kicad_pcb"], changed(lambda b: b"# hi\n" + b)), "words first": ([], changed(lambda b: b"; hi\n" + b)),
    "empty": ([], changed(lambda b: b"")), "junk": ([], changed(lambda b: b"junk")), "sheet": ([], changed(lambda b: b.replace(b"kicad_pcb", b"kicad_sch", 1))),
    "newer": ([], changed(lambda b: re.sub(rb"\(version \d+\)", b"(version 20991231)", b, count=1))), "newer nameless": ([], changed(lambda b: re.sub(rb"\(generator_version [^)]*\)", b"", re.sub(rb"\(version \d+\)", b"(version 20991231)", b, count=1)))),
    "bare": (["-o", "o.kicad_pcb", "--report-format", "json"], changed(lambda b: b'(kicad_pcb (version 20240108) (generator "x"))')),
    "named layer": (["-o", "o.kicad_pcb", "--report-format", "json"], changed(lambda b: b.replace(b'(0 "F.Cu" signal)', b'(0 "F.Cu" signal "Top Side")'))),
    "folder": (["-o", "dd"], folder("dd")), "full folder": (["-o", "dd"], folder("dd", True)), "folder slash": (["-o", "dd/"], folder("dd")), "here": (["-o", "."], None), "under a file": (["-o", "in.kicad_pcb/x"], None), "new folder": (["-o", "a/b/x"], None),
    "locked folder": (["-o", "ro/x"], lambda d: (d / "ro").mkdir(mode=0o555)), "report nowhere": (["-o", "o.kicad_pcb", "--report-format", "json", "--report-file", "no/r.json"], None),
}


def main():
    args = sys.argv[1:]
    keep = Path(args.pop(args.index("--keep") + 1)).resolve() if "--keep" in args else None
    cli, *boards = [a for a in args if a != "--keep"]
    cli = str(Path(cli).resolve())
    if boards: todo = [(b, Path(b).resolve(), ["-o", "o.kicad_pcb", "--report-format", "json"], None) for b in boards]
    else:
        todo = [(str(b.relative_to(SRC)), b, ["-o", "o.kicad_pcb", "--report-format", "json"], None) for f in ("demos", "qa/data") for b in sorted((SRC / f).rglob("*.kicad_pcb")) if b.stat().st_size < 20_000_000]
        todo += [(f"option: {n}", SMALL, a, p) for n, (a, p) in OPTIONS.items()]
    if keep: keep.mkdir(parents=True, exist_ok=True)

    def one(x):
        name, board, a, prepare = x
        file = keep / (re.sub(r"\W", "_", name) + ".json") if keep else None
        if file and file.exists(): want = json.loads(file.read_text())
        else:
            want = run(KICAD, board, a, prepare)
            if file: file.write_text(json.dumps(want))
        got = run(cli, board, a, prepare)
        off = [n for n, w, g in zip(("exit", "stdout", "stderr"), want, got) if w != g]
        loose = False
        for n in sorted({*want[3], *got[3]}):
            w, g = want[3].get(n), got[3].get(n)
            if w == g: continue
            if w and g and w[1] == g[1]: loose = True
            else: off.append(f"file {n}{'' if g else ' (not written)'}{'' if w else ' (not in KiCad)'}")
        return name, want, got, off, loose

    same = ids = refused = 0
    with ThreadPoolExecutor(int(os.environ.get("P", "6"))) as pool:
        for name, want, got, off, loose in pool.map(one, todo):
            if not off:
                same += 1; ids += loose
                continue
            if got[0] == 2 and "unsupported command or options" in got[2]: refused += 1
            print("DIFF", name, ", ".join(off), "".join(f"\n   {n}: KiCad {want[i]!r:.400}\n   {' ' * len(n)}  ours  {got[i]!r:.400}" for i, n in enumerate(("exit", "stdout", "stderr")) if n in off), flush=True)
    print(f"{same} of {len(todo)} the same, {ids} of them but for ids and the order they give; {refused} refused by ours")
    sys.exit(same < len(todo))


if __name__ == "__main__": main()
