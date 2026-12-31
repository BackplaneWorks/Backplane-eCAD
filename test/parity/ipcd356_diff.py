#!/usr/bin/env python3
"""Compare `pcb export ipcd356` across KiCad's demo and QA boards against KiCad 17.4.

Usage: python3 test/parity/ipcd356_diff.py BLOOD_CLI [board ...]

Compares exit codes and byte-for-byte IPC-D-356 output (ignoring the `P  JOB` / header
timestamp/generator lines if any) with BLOOD_KICAD_NO_BRIDGE=1.
"""
import collections
import concurrent.futures
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

HOME = os.path.expanduser("~")
ORACLE = os.environ.get(
    "KICAD_CLI",
    os.path.join(HOME, ".backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli"),
)
def _default_ref() -> Path:
    here = Path(__file__).resolve()
    for p in here.parents:
        cand = p / ".ref/Backplane_KiCad"
        if cand.is_dir():
            return cand
    return here.parents[2] / ".ref/Backplane_KiCad"

REF = Path(os.environ.get("KICAD_SRC", str(_default_ref())))
TMP = (os.environ.get("BP_TMP") or tempfile.gettempdir())

HDR_SKIP = re.compile(rb"^(C  IPC-D-356|P  JOB|C  File created|C  Created by)")


def norm(data: bytes) -> bytes:
    lines = []
    for line in data.splitlines():
        if HDR_SKIP.match(line):
            continue
        lines.append(line)
    return b"\n".join(lines)


def run_one(cli, board: Path, work: Path):
    env = {k: v for k, v in os.environ.items() if not k.startswith("BLOOD_KICAD")}
    if cli != ORACLE:
        env |= {"BLOOD_KICAD_NO_BRIDGE": "1", "BLOOD_KICAD_BRIDGE": "/nonexistent"}
    out = work / "out.d356"
    r = subprocess.run(
        [cli, "pcb", "export", "ipcd356", "-o", str(out), str(board)],
        cwd=work,
        env=env,
        capture_output=True,
        text=True,
        timeout=60,
    )
    data = out.read_bytes() if out.is_file() else None
    return r.returncode, r.stderr.strip(), data


def compare(job):
    cli, board = job
    with tempfile.TemporaryDirectory(prefix="d356-", dir=TMP) as t:
        a, b = Path(t, "a"), Path(t, "b")
        a.mkdir()
        b.mkdir()
        k_rc, k_err, k_data = run_one(ORACLE, board, a)
        b_rc, b_err, b_data = run_one(cli, board, b)
        if k_rc != 0 and k_rc == b_rc and k_data is None and b_data is None:
            return ("BOTH_ERR", board, f"rc={k_rc}")
        if k_rc != b_rc:
            return ("DIFF", board, f"rc oracle={k_rc} blood={b_rc} k_err={k_err[:80]!r} b_err={b_err[:80]!r}")
        if (k_data is None) != (b_data is None):
            return ("DIFF", board, f"file presence oracle={k_data is not None} blood={b_data is not None}")
        if k_data is None:
            return ("SAME", board, "no file")
        kn, bn = norm(k_data), norm(b_data)
        if kn == bn:
            return ("SAME", board, f"{len(kn)} bytes")
        kl, bl = kn.splitlines(), bn.splitlines()
        for idx, (x, y) in enumerate(zip(kl, bl)):
            if x != y:
                return ("DIFF", board, f"line {idx + 1} (lines {len(kl)} vs {len(bl)}): k={x!r} b={y!r}")
        return ("DIFF", board, f"line count oracle={len(kl)} blood={len(bl)}")


def discover_boards():
    boards = []
    for sub in ("demos", "qa/data"):
        p = REF / sub
        if p.is_dir():
            boards.extend(sorted(p.rglob("*.kicad_pcb")))
    return boards


def main():
    cli = os.path.abspath(sys.argv[1])
    boards = [Path(a).resolve() for a in sys.argv[2:]] or discover_boards()
    tally = collections.Counter()
    diffs = []
    with concurrent.futures.ThreadPoolExecutor(int(os.environ.get("KICAD_INTERCHANGE_JOBS", "8"))) as pool:
        for status, board, detail in pool.map(compare, [(cli, b) for b in boards]):
            tally[status] += 1
            if status == "DIFF":
                rel = board.relative_to(REF) if str(board).startswith(str(REF)) else board
                diffs.append((str(rel), detail))
                print(f"DIFF {rel}: {detail}", flush=True)
    print(f"\n{len(boards)} boards: {tally['SAME']} byte-identical, {tally['BOTH_ERR']} both refused, {tally['DIFF']} different")
    sys.exit(1 if tally["DIFF"] else 0)


if __name__ == "__main__":
    main()
