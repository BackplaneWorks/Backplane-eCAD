"""Compare standalone sym/fp downgrade on copies of KiCad QA libraries.

Usage: library_downgrade_folders.py OURS KICAD KICAD_SOURCE
"""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def tree(folder):
    if folder.is_file():
        return {folder.name: folder.read_bytes()}
    return {p.relative_to(folder): None if p.is_dir() else p.read_bytes()
            for p in folder.rglob("*")}


def run(exe, src, dest, kind, target, options):
    dest.mkdir()
    output = dest / ("out.pretty" if kind == "fp" else "out.kicad_sym")
    if options == ("taken",):
        output.mkdir()
        options = ("--force",)
    proc = subprocess.run([exe, kind, "downgrade", "--target", target, *options,
                           "--report", dest / "report.txt", "-o", output, src],
                          env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1",
                                   KICAD_CONFIG_HOME=str(dest.parent / "cfg")),
                          timeout=60, capture_output=True)
    return proc.returncode, proc.stdout, proc.stderr, tree(dest)


def main():
    ours, reference, source = map(Path, sys.argv[1:])
    qa = source.resolve() / "qa/data"
    with tempfile.TemporaryDirectory(dir=os.getenv("BP_TMP")) as tmp:
        root = Path(tmp).resolve()
        # Seed the isolated library tables before comparing command diagnostics.
        subprocess.run([reference.resolve(), "version"], check=True, timeout=60,
                       env=dict(os.environ, KICAD_CONFIG_HOME=str(root / "cfg")),
                       capture_output=True)
        sym = root / "connectors.kicad_symdir"
        shutil.copytree(qa / "common/git/acme-library/connectors.kicad_symdir", sym)
        fp = root / "nested.pretty"
        fp.mkdir()
        parts = qa / "libraries/Resistor_SMD.pretty"
        shutil.copy(parts / "R_0402_1005Metric.kicad_mod", fp)
        deep = fp / "sub folder" / "more.pretty"
        deep.mkdir(parents=True)
        shutil.copy(parts / "R_0603_1608Metric.kicad_mod", deep)
        (deep / "empty").mkdir()
        for name in ("notes.txt", "work.lck", ".hidden/text", "old-backups/text",
                     "node_modules/text", "cache/CACHEDIR.TAG", "cache/text"):
            item = deep / name
            item.parent.mkdir(exist_ok=True)
            item.write_bytes(b"sample")
        flat_sym = root / "passives.kicad_sym"
        shutil.copy(qa / "common/git/acme-library/passives.kicad_sym", flat_sym)
        flat_fp = root / "flat.pretty"
        flat_fp.mkdir()
        shutil.copy(parts / "R_0402_1005Metric.kicad_mod", flat_fp)
        empty_sym = root / "empty.kicad_symdir"
        empty_fp = root / "empty.pretty"
        empty_sym.mkdir()
        empty_fp.mkdir()
        count = failures = 0
        for kind, src in (("sym", sym), ("fp", fp), ("sym", flat_sym),
                          ("fp", flat_fp), ("sym", empty_sym), ("fp", empty_fp)):
            before = tree(src)
            for target in ("9.0", "10.0"):
                for options in ((), ("--force",), ("--force", "--drop-approximations"),
                                ("--dry-run",), ("taken",)):
                    count += 1
                    results = []
                    for side, exe in (("ref", reference), ("ours", ours)):
                        results.append(run(exe.resolve(), src, root / f"{side}{count}", kind, target, options))
                        assert tree(src) == before, "source library changed"
                    a, b = results
                    if a != b:
                        failures += 1
                        print(src.name, target, options, a[:3], b[:3])
                        for key in sorted(a[3].keys() | b[3].keys()):
                            if a[3].get(key, False) != b[3].get(key, False):
                                print(key, str(a[3].get(key, False))[:90], str(b[3].get(key, False))[:90])
        print(f"{count - failures}/{count} matched")
        return int(bool(failures))


if __name__ == "__main__":
    sys.exit(main())
