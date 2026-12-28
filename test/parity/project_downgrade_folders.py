#!/usr/bin/env python3
"""Compare where `project downgrade` agrees to write: exit code, answer and every file there after it.

usage: project_downgrade_folders.py OURS KICAD

Each case runs in a new folder with a project in `src`, a link `alias` to that and a link `gone` to nothing. Exits 1
on any difference.
"""
import os, re, subprocess, sys, tempfile

CLOCK = re.compile(r"\d\d:\d\d:\d\d( [AP]M)?:")
BOARD = """(kicad_pcb (version 20241229) (generator "pcbnew") (generator_version "9.0") (general (thickness 1.6))
 (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)))
"""
FOLDERS = """src src/ src/new src/new/deep src/sub src/sub/new src/../src/new alias alias/new alias/new/deep alias/sub/new
alias/../out back/alias/new srcs src.old out out/deep full gone gone/new""".split()


def answer(tool, out, whole, env):
    with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as top:
        for d in ("src/sub", "back", "full"): os.makedirs(os.path.join(top, d))
        os.symlink("src", os.path.join(top, "alias"))
        os.symlink("../src", os.path.join(top, "back/alias"))
        os.symlink("nothing", os.path.join(top, "gone"))
        for name, text in (("src/a.kicad_pro", '{"meta":{"filename":"a.kicad_pro","version":3}}\n'), ("src/a.kicad_pcb", BOARD), ("full/x", "x")):
            with open(os.path.join(top, name), "w") as f: f.write(text)
        r = subprocess.run([tool, "project", "downgrade", "--target", "9.0", "-o", os.path.join(top, out) if whole else out, "src/a.kicad_pro"],
                           cwd=top, capture_output=True, timeout=60, env=env)
        said = [x.replace(top, "@") for x in (r.stdout + r.stderr).decode("utf8", "replace").splitlines() if not CLOCK.match(x)]
        return r.returncode, said, sorted(os.path.relpath(os.path.join(d, n), top) for d, ds, ns in os.walk(top) for n in ds + ns)


def main():
    ours, kicad = map(os.path.abspath, sys.argv[1:3])
    env = dict(os.environ, LC_ALL="C")
    same = total = 0
    for out in FOLDERS:
        for whole in (False, True):
            total += 1
            o, k = answer(ours, out, whole, dict(env, BLOOD_KICAD_NO_BRIDGE="1")), answer(kicad, out, whole, env)
            if o == k: same += 1
            else: print(f"differ: {out}{' in full' if whole else ''}\n  KiCad {k}\n  ours  {o}")
    print(f"{same} of {total} the same")
    return same != total


if __name__ == "__main__":
    sys.exit(main())
