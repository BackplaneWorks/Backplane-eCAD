#!/usr/bin/env python3
"""Byte-for-byte parity sweep of `pcb export bom` against KiCad 17.4.

Usage:
  python3 test/parity/pcb_bom_diff.py BLOOD_CLI [--all] [--options-only] [BOARD.kicad_pcb ...]

With no board paths (or `--all`), sweeps all KiCad demo, QA, and public boards under
`.ref/Backplane_KiCad` and `test/parity/pub-boards` with default options, plus a full
option-by-option matrix on representative boards (including `--variant` on `choices.kicad_pcb`).
Runs with `BLOOD_KICAD_NO_BRIDGE=1` so any bridge fallback is reported as REFUSED.
"""
import argparse
import csv
import io
import concurrent.futures
import difflib
import os
import subprocess
import sys
import tempfile
from pathlib import Path

KICAD = os.environ.get(
    "KICAD_CLI",
    os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli"),
)
TMP = (os.environ.get("BP_TMP") or tempfile.gettempdir())

OPTION_WAYS = [
    ("default", []),
    ("group_sort_norng", ["--group-by", "Value,Footprint,DNP", "--sort-field", "Value", "--ref-range-delimiter", ""]),
    ("sort_desc", ["--sort-field", "Reference", "--sort-asc", "false"]),
    ("all_fields_keep", ["--fields", "*", "--sort-field", "Footprint", "--group-by", "Value", "--keep-line-breaks", "--keep-tabs"]),
    ("gen_fields_dnp", [
        "--fields", "ITEM_NUMBER,Reference,Value,Footprint,QUANTITY,DNP,EXCLUDE_FROM_BOM,EXCLUDE_FROM_BOARD,EXCLUDE_FROM_SIM",
        "--labels", "#,Ref,Val,FP,Qty,DNP,NoBOM,NoBrd,NoSim",
        "--group-by", "Reference", "--sort-field", "QUANTITY", "--exclude-dnp",
    ]),
    ("preset_grouped", ["--preset", "Grouped By Value", "--format-preset", "CSV"]),
    ("preset_semicolons", ["--preset", "Default Editing", "--format-preset", "Semicolons"]),
    ("preset_tsv", ["--preset", "Grouped By Value and Footprint", "--format-preset", "TSV"]),
    ("filter_bom", ["--filter", "R?*", "--include-byte-order-mark"]),
    ("filter_regex_all", ["--filter", "/^[cCrR]\\d+$/", "--filter-scope", "all", "--fields", "Reference,Value"]),
    ("filter_vis_delims", ["--filter", "10", "--filter-scope", "visible", "--field-delimiter", ";", "--string-delimiter", "'", "--ref-delimiter", " "]),
]


def _find_repo_root() -> Path:
    for p in Path(__file__).resolve().parents:
        if (p / ".ref" / "Backplane_KiCad").is_dir():
            return p
    return Path(__file__).resolve().parents[2]


def _discover_boards(root: Path) -> list[Path]:
    boards = []
    for base in (
        root / "test" / "parity" / "pub-boards",
        root / ".ref" / "Backplane_KiCad" / "demos",
        root / ".ref" / "Backplane_KiCad" / "qa" / "data",
    ):
        if base.is_dir():
            boards.extend(sorted(base.rglob("*.kicad_pcb")))
    return boards


def _run_one(cli: str, board: Path, opts: list[str], out_path: Path):
    env = {k: v for k, v in os.environ.items() if not k.startswith("BLOOD_KICAD")}
    env["BLOOD_KICAD_NO_BRIDGE"] = "1"
    env["BLOOD_KICAD_BRIDGE"] = "/nonexistent"
    try:
        r = subprocess.run(
            [cli, "pcb", "export", "bom", *opts, "-o", str(out_path), str(board)],
            capture_output=True,
            text=True,
            env=env,
            timeout=120,
        )
    except subprocess.TimeoutExpired:
        return {"rc": -1, "warns": [], "bytes": None, "refused": "", "err": "timeout"}
    warns = sorted(l for l in (r.stdout + "\n" + r.stderr).splitlines() if l.startswith("Warning:"))
    data = out_path.read_bytes() if out_path.is_file() else None
    refused = next((l for l in r.stderr.splitlines() if "not written natively" in l or "unsupported" in l.lower()), "")
    return {"rc": r.returncode, "warns": warns, "bytes": data, "refused": refused, "err": r.stderr.strip()}


def compare_case(job):
    cli, board, label, opts, multi_template = job
    with tempfile.TemporaryDirectory(dir=TMP, prefix="pcbbom-") as td:
        t = Path(td)
        k_dir, b_dir = t / "k", t / "b"
        k_dir.mkdir()
        b_dir.mkdir()
        out_name = multi_template if multi_template else "out.csv"
        a = _run_one(KICAD, board, opts, k_dir / out_name)
        b = _run_one(cli, board, opts, b_dir / out_name)
        # Released 17.4 and KiCad 11 can throw bad_any_cast on --sort-asc.
        # Compare with the opposite order of the same reference export in that case.
        if (label.endswith(":sort_desc") and a["rc"] in (255, 4294967295)
                and a["bytes"] is None and "bad_any_cast" in a["err"]):
            asc = _run_one(KICAD, board, ["--sort-field", "Reference"], k_dir / "ascending.csv")
            if asc["rc"] or not asc["bytes"] or b["rc"] or not b["bytes"] or b["warns"] != asc["warns"]:
                return ("FAIL", label, f"ascending={asc['rc']} descending={b['rc']}")
            def rows(blob):
                return list(csv.reader(io.StringIO(blob.decode("utf-8-sig"), newline="")))
            expected = rows(asc["bytes"])
            if len(expected) < 3 or rows(b["bytes"]) != expected[:1] + expected[:0:-1]:
                return ("FAIL", label, "descending rows differ from reversed ascending export")
            return ("REVERSED", label, "KiCad bad_any_cast, checked against ascending reference rows")
        if multi_template:
            kf = {p.name: p.read_bytes() for p in sorted(k_dir.iterdir()) if p.is_file()}
            bf = {p.name: p.read_bytes() for p in sorted(b_dir.iterdir()) if p.is_file()}
            if (a["rc"] == 0) != (b["rc"] == 0):
                return ("FAIL", label, f"exit k={a['rc']} b={b['rc']} b_err={b['err'][:140]!r}")
            if a["rc"] != 0:
                return ("BOTH_ERR", label, f"both exited {a['rc']}/{b['rc']}")
            if kf != bf:
                return ("FAIL", label, f"multi-variant files differ k={sorted(kf)} b={sorted(bf)}")
            return ("SAME", label, f"{len(kf)} files byte-identical")

        if a["rc"] != 0 and b["rc"] != 0 and a["bytes"] == b["bytes"]:
            return ("BOTH_ERR", label, f"both exited {a['rc']}/{b['rc']}")
        if b["rc"] == 2 and a["rc"] == 0 and b["refused"]:
            return ("REFUSED", label, b["refused"])
        if a["bytes"] != b["bytes"]:
            if a["bytes"] is None or b["bytes"] is None:
                return ("FAIL", label, f"exit k={a['rc']} b={b['rc']} b_err={b['err'][:140]!r}")
            at = a["bytes"].decode("utf-8", "replace").splitlines()
            bt = b["bytes"].decode("utf-8", "replace").splitlines()
            d = [l for l in difflib.unified_diff(at, bt, n=0, lineterm="") if l[:3] not in ("---", "+++") and l[:2] != "@@"]
            if sorted(at) == sorted(bt):
                return ("ORDER", label, " ".join(d[:2])[:200])
            return ("FAIL", label, f"{len(d)} lines: " + " ".join(d[:4])[:260])
        if a["rc"] != b["rc"] or a["warns"] != b["warns"]:
            return ("WARN", label, f"rc={a['rc']}/{b['rc']} warns={a['warns']}/{b['warns']}")
        return ("SAME", label, "")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("cli")
    ap.add_argument("boards", nargs="*")
    ap.add_argument("--all", action="store_true")
    ap.add_argument("--options-only", action="store_true")
    ap.add_argument("-v", "--verbose", action="store_true")
    args = ap.parse_args()

    cli = str(Path(args.cli).resolve())
    root = _find_repo_root()
    worktree_root = Path(__file__).resolve().parents[2]
    jobs = []

    if not args.options_only:
        boards = [Path(b).resolve() for b in args.boards] if args.boards else _discover_boards(root)
        for b in boards:
            jobs.append((cli, b, f"corpus:{b.name}", [], None))

    if args.options_only or not args.boards or args.all:
        opt_boards = [
            root / ".ref/Backplane_KiCad/demos/complex_hierarchy/complex_hierarchy.kicad_pcb",
            root / ".ref/Backplane_KiCad/demos/video/video.kicad_pcb",
            root / "test/parity/pub-boards/quad_power_profiler/quad_power_profiler.kicad_pcb",
            root / "test/parity/pub-boards/fm1_main/fm1_main.kicad_pcb",
            root / "test/parity/pub-boards/usb-test-board/usb-test-board.kicad_pcb",
        ]
        for b in opt_boards:
            if not b.is_file():
                continue
            for wname, wopts in OPTION_WAYS:
                jobs.append((cli, b, f"opt:{b.stem}:{wname}", wopts, None))
        choices = worktree_root / "test/parity/pcb_shapes/choices/choices.kicad_pcb"
        if choices.is_file():
            jobs.append((cli, choices, "opt:choices:variant_A", ["--variant", "A"], None))
            jobs.append((cli, choices, "opt:choices:variant_B", ["--variant", "B"], None))
            jobs.append((cli, choices, "opt:choices:variant_multi_tpl", ["--variant", "A", "--variant", "B"], "bom_${VARIANT}.csv"))
            jobs.append((cli, choices, "opt:choices:variant_multi_no_tpl", ["--variant", "A", "--variant", "B"], None))
            jobs.append((cli, choices, "opt:choices:variant_unknown", ["--variant", "NoSuchVar"], None))

    counts = {}
    with concurrent.futures.ThreadPoolExecutor(int(os.environ.get("JOBS", "6"))) as pool:
        for state, label, why in pool.map(compare_case, jobs):
            counts[state] = counts.get(state, 0) + 1
            if args.verbose or state not in ("SAME", "BOTH_ERR"):
                print(f"[{state}] {label}: {why}", flush=True)

    summary = ", ".join(f"{k}={v}" for k, v in sorted(counts.items()))
    print(f"\npcb_bom_diff: total={len(jobs)} {summary}")
    bad = sum(counts.get(k, 0) for k in ("FAIL", "ORDER", "WARN", "REFUSED"))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
