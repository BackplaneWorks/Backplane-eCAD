#!/usr/bin/env python3
"""Differential parity checker for `pcb drc` against live KiCad 17.4 (`BLOOD_KICAD_NO_BRIDGE=1`).

Usage:
  python3 test/parity/drc_diff.py BLOOD_CLI --options [BOARD.kicad_pcb]
  python3 test/parity/drc_diff.py BLOOD_CLI --demos
  python3 test/parity/drc_diff.py BLOOD_CLI BOARD.kicad_pcb ...
"""
import argparse
import json
import os
import subprocess
import sys
import tempfile
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

DEFAULT_ORACLE = os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli")


def find_ref_root() -> Path:
    for p in Path(__file__).resolve().parents:
        if (p / ".ref/Backplane_KiCad").is_dir():
            return p / ".ref/Backplane_KiCad"
    raise RuntimeError("could not locate .ref/Backplane_KiCad")


def make_env(kicad_cli: str) -> dict:
    env = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1")
    env.pop("BLOOD_KICAD_BRIDGE", None)
    share = Path(kicad_cli).resolve().parent.parent / "share/kicad"
    if share.is_dir():
        env["KICAD_STOCK_DATA_HOME"] = str(share)
    return env


def norm_drc_json(path: str) -> dict:
    d = json.loads(Path(path).read_text())
    out = {"coordinate_units": d.get("coordinate_units")}
    for sec in ("violations", "unconnected_items", "schematic_parity"):
        c = Counter()
        for v in d.get(sec, []):
            items = tuple(sorted(
                (round(it.get("pos", {}).get("x", 0.0), 3), round(it.get("pos", {}).get("y", 0.0), 3))
                for it in v.get("items", [])
            ))
            c[(v.get("type"), v.get("severity"), v.get("excluded", False), items)] += 1
        out[sec] = c
    return out


def compare_one(blood_cli: str, kicad_cli: str, board: Path, env: dict):
    with tempfile.TemporaryDirectory(prefix="drc-diff-", dir=os.environ.get("BP_TMP", "/data/bp-tmp")) as tmp:
        ko, bo = os.path.join(tmp, "k.json"), os.path.join(tmp, "b.json")
        kr = subprocess.run([kicad_cli, "pcb", "drc", "--format", "json", "--severity-all", "-o", ko, str(board)],
                            capture_output=True, text=True, env=env)
        br = subprocess.run([blood_cli, "pcb", "drc", "--format", "json", "--severity-all", "-o", bo, str(board)],
                            capture_output=True, text=True, env=env)
        if kr.returncode != br.returncode:
            return (board, f"rc k={kr.returncode} b={br.returncode}")
        if kr.returncode != 0:
            return (board, "BOTH_ERR")
        kn, bn = norm_drc_json(ko), norm_drc_json(bo)
        if kn != bn:
            for sec in ("violations", "unconnected_items", "schematic_parity"):
                if kn[sec] != bn[sec]:
                    return (board, f"{sec}: -k={sum((kn[sec]-bn[sec]).values())} +b={sum((bn[sec]-kn[sec]).values())}")
            return (board, f"units k={kn['coordinate_units']} b={bn['coordinate_units']}")
        return (board, None)


def run_options(blood_cli: str, kicad_cli: str, board: str, env: dict) -> int:
    board = os.path.abspath(board)
    ok = 0
    with tempfile.TemporaryDirectory(prefix="drc-opt-", dir=os.environ.get("BP_TMP", "/data/bp-tmp")) as tmp:
        mv = os.path.join(tmp, "mv.kicad_pcb")
        Path(mv).write_text(
            '(kicad_pcb (version 20241229) (generator "pcbnew")\n'
            '  (general (thickness 1.6))\n'
            '  (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user))\n'
            '  (variants (variant (name "Var1") (description "one")) (variant (name "Var2") (description "two")))\n'
            '  (gr_rect (start 0 0) (end 20 15) (layer "Edge.Cuts") (width 0.1))\n'
            ')\n'
        )
        cases = [
            ("default_rpt", [board]),
            ("default_json", ["--format", "json", board]),
            ("json_mm", ["--format", "json", "--units", "mm", "-o", "a.json", board]),
            ("json_in", ["--format", "json", "--units", "in", "-o", "a.json", board]),
            ("json_mils", ["--format", "json", "--units", "mils", "-o", "a.json", board]),
            ("rpt_in", ["--format", "report", "--units", "in", "-o", "a.rpt", board]),
            ("rpt_mils", ["--format", "report", "--units", "mils", "-o", "a.rpt", board]),
            ("sev_err", ["--format", "json", "--severity-error", "-o", "a.json", board]),
            ("sev_warn", ["--format", "json", "--severity-warning", "-o", "a.json", board]),
            ("sev_excl", ["--format", "json", "--severity-exclusions", "-o", "a.json", board]),
            ("sev_all", ["--format", "json", "--severity-all", "-o", "a.json", board]),
            ("all_tracks", ["--format", "json", "--all-track-errors", "-o", "a.json", board]),
            ("sch_parity", ["--format", "json", "--schematic-parity", "-o", "a.json", board]),
            ("exit_viol", ["--format", "json", "--exit-code-violations", "-o", "a.json", board]),
            ("save_no_refill", ["--save-board", "-o", "a.rpt", board]),
            ("bad_fmt", ["--format", "xml", "-o", "a.json", board]),
            ("bad_units", ["--units", "cm", "-o", "a.json", board]),
            ("missing_board", ["-o", "a.rpt", os.path.join(tmp, "nope.kicad_pcb")]),
            ("var_one", ["--format", "json", "--variant", "Var1", "-o", "a.json", mv]),
            ("var_multi_tok", ["--format", "json", "--variant", "Var1", "--variant", "Var2", "-o", "out-${VARIANT}.json", mv]),
            ("var_bad_then_good", ["--format", "json", "--variant", "BadVar", "--variant", "Var1", "-o", "out-${VARIANT}.json", mv]),
            ("var_unknown", ["--format", "json", "--variant", "NoSuchVar", "-o", "a.json", mv]),
        ]
        for name, argv in cases:
            res = []
            for tag, exe in [("k", kicad_cli), ("b", blood_cli)]:
                d = os.path.join(tmp, f"{name}_{tag}")
                os.makedirs(d)
                r = subprocess.run([exe, "pcb", "drc", *argv], cwd=d, capture_output=True, text=True, env=env)
                files = sorted(os.listdir(d))
                fp = os.path.join(d, files[0]) if files else ""
                res.append((r.returncode, files, fp, r.stderr.strip()))
            (krc, kf, kfp, kerr), (brc, bf, bfp, berr) = res
            why = []
            if krc != brc:
                why.append(f"rc k={krc} b={brc}")
            if kf != bf:
                why.append(f"files k={kf} b={bf}")
            elif krc == 0 and kfp.endswith(".json"):
                if norm_drc_json(kfp) != norm_drc_json(bfp):
                    why.append("json content differs")
            if name in ("var_bad_then_good", "var_unknown") and kerr != berr:
                why.append(f"stderr k={kerr!r} b={berr!r}")
            if not why:
                ok += 1
                print(f"PASS opt/{name} (rc={brc})")
            else:
                print(f"FAIL opt/{name}: {'; '.join(why)}")
    print(f"Options: {ok}/{len(cases)} passed")
    return 0 if ok == len(cases) else 1


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("blood_cli")
    ap.add_argument("boards", nargs="*")
    ap.add_argument("--options", action="store_true", help="Run CLI option/variant/error parity suite")
    ap.add_argument("--demos", action="store_true", help="Run all 24 KiCad demo boards")
    ap.add_argument("--kicad-cli", default=os.environ.get("KICAD_CLI", DEFAULT_ORACLE))
    ap.add_argument("-j", "--jobs", type=int, default=6)
    args = ap.parse_args()

    env = make_env(args.kicad_cli)
    if args.options:
        sample = args.boards[0] if args.boards else str(
            find_ref_root() / "demos/complex_hierarchy/complex_hierarchy.kicad_pcb"
        )
        return run_options(args.blood_cli, args.kicad_cli, sample, env)

    boards = sorted((find_ref_root() / "demos").rglob("*.kicad_pcb")) if args.demos else [Path(b) for b in args.boards]
    if not boards:
        ap.error("pass boards, --demos, or --options")

    passed = both_err = 0
    fails = []
    with ThreadPoolExecutor(max_workers=args.jobs) as ex:
        for p, res in ex.map(lambda b: compare_one(args.blood_cli, args.kicad_cli, b, env), boards):
            if res is None:
                passed += 1
            elif res == "BOTH_ERR":
                both_err += 1
            else:
                fails.append((p, res))
    for p, msg in fails:
        print(f"FAIL {p}: {msg}")
    print(f"DRC boards: {passed} passed, {both_err} both_err, {len(fails)} failed (of {len(boards)})")
    return 0 if not fails else 1


if __name__ == "__main__":
    sys.exit(main())
