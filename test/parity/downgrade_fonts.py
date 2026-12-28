#!/usr/bin/env python3
"""The fonts that `pcb`, `sch` and `project downgrade` say are missing, against kicad-cli: KiCad's own designs that name fonts, to both older versions, written and as a dry run.

usage: downgrade_fonts.py OURS KICAD KICAD_SOURCE
"""
import os, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path


def main():
    tools, src = [os.path.abspath(x) for x in sys.argv[1:3]], Path(sys.argv[3])
    files = [f for d in ("demos", "qa/data") for ext in ("kicad_pcb", "kicad_sch") for f in sorted((src / d).rglob("*." + ext)) if f.stat().st_size < 8_000_000 and b'(face "' in f.read_bytes()]
    jobs = {("pcb" if f.suffix == ".kicad_pcb" else "sch", f) for f in files if f.suffix == ".kicad_pcb" or f.with_suffix(".kicad_pro").exists()} | {("project", p) for f in files for p in f.parent.glob("*.kicad_pro")}
    top = tempfile.mkdtemp(prefix="fonts-", dir=os.environ.get("BP_TMP"))

    def one(job):
        n, ((kind, f), to, dry) = job
        said = []
        for k, tool in enumerate(tools):
            d = Path(top, f"{n}-{k}"); d.mkdir()
            p = subprocess.run([tool, kind, "downgrade", "--target", to, *(["--dry-run"] if dry else ["--force", "-o", str(d / ("o.kicad_pcb" if kind == "pcb" else "o"))]), str(f)], capture_output=True, text=True, errors="replace", timeout=120, env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1", LC_ALL="C"))
            said.append((p.returncode, [re.sub(r"^.*?: ", "", line) for line in (p.stdout + p.stderr).split("\n") if "not found; subst" in line]))
            shutil.rmtree(d)
        return job[1], said

    all_jobs = [(j, to, dry) for j in sorted(jobs) for to in ("10.0", "9.0") for dry in (False, True)]
    wrong = named = 0
    with ThreadPoolExecutor(int(os.environ.get("P", "10"))) as pool:
        for ((kind, f), to, dry), (a, b) in pool.map(one, enumerate(all_jobs)):
            named += bool(b[1])
            if a != b: wrong += 1; print("DIFFERENT", kind, f.name, to, "dry" if dry else "", a, b)
    shutil.rmtree(top)
    print(f"{len(all_jobs) - wrong} of {len(all_jobs)} the same, fonts are missing in {named}")
    return 1 if wrong else 0


if __name__ == "__main__":
    sys.exit(main())
