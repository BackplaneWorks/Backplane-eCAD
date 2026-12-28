#!/usr/bin/env python3
"""Exports that need temporary files (VRML, GLB, ODB++ with part heights) when TMPDIR is no use, and when no folder is.

  python3 test/parity/temp_folder.py CLI BOARD_WITH_STEP_MODELS BOARD_WITHOUT

CLI must have its backplane-step2glb. A TMPDIR that cannot be written to is passed over without a word, and the file is the usual one.
With no folder at all (bwrap, everything read-only but the output) an export that would lose a STEP model fails, says why, writes nothing and
leaves a file of that name alone; a board without STEP models is exported as usual.
"""
import os, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

CLI = os.path.abspath(sys.argv[1])
FORMATS = {"vrml": "wrl", "glb": "glb", "odb": "zip"}
bad = 0


def say(name, ok, more=""):
    global bad
    bad += not ok
    print("ok  " if ok else "FAIL", name, "" if ok else more, flush=True)


def content(f):
    """The bytes without the time of the export; an ODB++ archive by its files."""
    if f.suffix == ".zip":
        import zipfile
        z = zipfile.ZipFile(f)
        return {n: re.sub(rb"(?m)^(CREATION_DATE|SAVE_DATE)=.*|^# 20\d\d-\d\d-\d\dT.*", b"", z.read(n)) for n in z.namelist() if not n.endswith("/")}
    return re.sub(rb"20\d\d-\d\d-\d\d[T ][\d:+-]+", b"", f.read_bytes())


def run(fmt, board, out, how):
    env = {k: v for k, v in os.environ.items() if k not in ("TMPDIR", "TMP", "TEMP")}
    cmd = [CLI, "pcb", "export", fmt, "-o", str(out), str(board)]
    if how != "good":
        env["TMPDIR"] = "/nonexistent/folder"
    if how == "none":
        cmd = ["bwrap", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--ro-bind", "/tmp", "/tmp", "--bind", str(out.parent), str(out.parent)] + cmd
    return subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=100)


def one(job):
    fmt, board, name, solid, root = job
    d = {how: root / f"{name}-{fmt}-{how}" for how in ("good", "bad", "none")}
    for x in d.values():
        x.mkdir()
    out = {how: x / f"b.{FORMATS[fmt]}" for how, x in d.items()}
    got = {how: run(fmt, board, out[how], how) for how in d}
    lines = []
    g, b, n = got["good"], got["bad"], got["none"]
    lines.append((f"{name} {fmt}: usual export", g.returncode == 0 and out["good"].exists(), g.stderr[-300:]))
    same = out["bad"].exists() and content(out["bad"]) == content(out["good"])
    lines.append((f"{name} {fmt}: unusable TMPDIR, same file, no word of it", b.returncode == g.returncode and same and "temporary" not in b.stdout + b.stderr, f"rc={b.returncode} same={same} {b.stderr[-300:]}"))
    if solid:
        lines.append((f"{name} {fmt}: no folder, fails and writes nothing", n.returncode != 0 and "error: " in n.stderr and "TMPDIR" in n.stderr and not list(d["none"].iterdir()), f"rc={n.returncode} {list(d['none'].iterdir())} {n.stderr[-300:]}"))
        out["none"].write_text("mine")
        again = run(fmt, board, out["none"], "none")
        lines.append((f"{name} {fmt}: no folder, an earlier file stays", again.returncode != 0 and out["none"].read_text() == "mine", f"rc={again.returncode}"))
    else:
        same = out["none"].exists() and content(out["none"]) == content(out["good"])
        lines.append((f"{name} {fmt}: no folder needed, as usual", n.returncode == g.returncode and same and "temporary" not in n.stderr, f"rc={n.returncode} same={same} {n.stderr[-300:]}"))
    return lines


def main():
    solid, plain = Path(sys.argv[2]).resolve(), Path(sys.argv[3]).resolve()
    root = Path(tempfile.mkdtemp(prefix="temp-folder-"))
    jobs = [(f, b, n, s, root) for f in FORMATS for b, n, s in ((solid, "solid", True), (plain, "plain", False))]
    with ThreadPoolExecutor(3) as pool:
        for lines in pool.map(one, jobs):
            for line in lines:
                say(*line)
    shutil.rmtree(root)
    print("failed:", bad)
    return bool(bad)


sys.exit(main())
