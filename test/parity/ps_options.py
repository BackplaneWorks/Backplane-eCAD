#!/usr/bin/env python3
"""Differential parity check for `pcb export ps` and `sch export ps`: blood-kicad-cli vs KiCad 17.4.

Usage:
  ps_options.py CLI [--options-only] [--corpus-only] [--jobs N] [--show N]

Compares every option, error exit code, output file set, and painted PostScript
drawing (via `ps_diff.compare`, ignoring %%CreationDate) with `BLOOD_KICAD_NO_BRIDGE=1`.
"""
import argparse
import os
import subprocess
import sys
import tempfile
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import ps_diff

ROOT = Path(__file__).resolve().parents[2]
ORACLE = os.environ.get("KICAD_CLI") or str(
    Path.home() / ".backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli"
)
SHARE = Path(ORACLE).resolve().parent.parent / "share/kicad"
ENV = {k: v for k, v in os.environ.items() if k != "BLOOD_KICAD_BRIDGE"}
ENV["BLOOD_KICAD_NO_BRIDGE"] = "1"
ENV.setdefault("KICAD_STOCK_DATA_HOME", str(SHARE))
for _k in ("symbol", "footprint", "template"):
    ENV.setdefault(f"KICAD10_{_k.upper()}_DIR", str(SHARE / (_k if _k == "template" else _k + "s")))


def ref_root() -> Path:
    r = ROOT / ".ref/Backplane_KiCad"
    if r.exists():
        return r
    return ROOT.parents[1] / ".ref/Backplane_KiCad"


def compare_dirs(rdir: Path, gdir: Path) -> tuple[str, str]:
    """Return (status, detail) where status is 'same', 'order', or 'diff'."""
    rfiles = sorted(p.relative_to(rdir).as_posix() for p in rdir.rglob("*") if p.is_file())
    gfiles = sorted(p.relative_to(gdir).as_posix() for p in gdir.rglob("*") if p.is_file())
    if rfiles != gfiles:
        return ("diff", f"files differ: ref={rfiles[:5]} got={gfiles[:5]}")
    order_note = ""
    for rel in rfiles:
        why = ps_diff.compare(str(gdir / rel), str(rdir / rel))
        if why:
            ah, ai = ps_diff.drawn((gdir / rel).read_text(encoding="latin-1"))
            bh, bi = ps_diff.drawn((rdir / rel).read_text(encoding="latin-1"))
            if ah == bh and Counter(ai) == Counter(bi):
                order_note = order_note or f"{rel}: order only"
            else:
                return ("diff", f"{rel}: {why}")
    return ("order", order_note) if order_note else ("same", "")


def run_case(cli_abs: str, domain: str, extra: list, inp: str | None, single_file: bool = False):
    with tempfile.TemporaryDirectory(prefix=f"ps-{domain}-", dir=os.environ.get("TMPDIR")) as tmp:
        rdir = Path(tmp) / "ref"
        gdir = Path(tmp) / "got"
        rdir.mkdir()
        gdir.mkdir()
        if single_file:
            r_out = str(rdir / "out.ps")
            g_out = str(gdir / "out.ps")
        else:
            r_out = str(rdir)
            g_out = str(gdir)
        rcmd = [ORACLE, domain, "export", "ps", "-o", r_out, *extra]
        gcmd = [cli_abs, domain, "export", "ps", "-o", g_out, *extra]
        if inp is not None:
            rcmd.append(inp)
            gcmd.append(inp)
        ref = subprocess.run(rcmd, capture_output=True, text=True, env=ENV, timeout=120)
        got = subprocess.run(gcmd, capture_output=True, text=True, env=ENV, timeout=120)
        if ref.returncode != got.returncode:
            return ("diff", f"rc ref={ref.returncode} got={got.returncode} (ref_err={ref.stderr.strip()[:100]!r} got_err={got.stderr.strip()[:100]!r})")
        if ref.returncode != 0:
            rfiles = list(rdir.rglob("*"))
            gfiles = list(gdir.rglob("*"))
            if bool(rfiles) != bool(gfiles):
                return ("diff", f"error-case output mismatch: ref={len(rfiles)} got={len(gfiles)}")
            return ("same", "")
        return compare_dirs(rdir, gdir)


def run_options(cli_abs: str):
    ref = ref_root()
    pcb = str(ref / "demos/complex_hierarchy/complex_hierarchy.kicad_pcb")
    sch = str(ref / "demos/complex_hierarchy/complex_hierarchy.kicad_sch")
    var_pcb = str(ref / "qa/data/cli/variants/variants.kicad_pcb")
    var_sch = str(ref / "qa/data/cli/variants/variants.kicad_sch")

    pcb_cases = [
        ("pcb_default_multi", ["-l", "F.Cu,B.Cu"], pcb, False),
        ("pcb_mode_single", ["--mode-single", "-l", "F.Cu,Edge.Cuts"], pcb, True),
        ("pcb_mode_multi_cl", ["--mode-multi", "-l", "F.Cu,B.Cu", "--cl", "Edge.Cuts"], pcb, False),
        ("pcb_mirror", ["-l", "B.Cu,B.SilkS", "--mirror"], pcb, False),
        ("pcb_erd_ev", ["-l", "F.SilkS,F.Fab", "--erd", "--ev"], pcb, False),
        ("pcb_ibt", ["-l", "F.Cu", "--ibt"], pcb, False),
        ("pcb_subtract_sm", ["-l", "F.SilkS", "--subtract-soldermask"], pcb, False),
        ("pcb_sketch_fab", ["-l", "F.Fab", "--sp", "--spn"], pcb, False),
        ("pcb_dnp_hide", ["-l", "F.Fab", "--hdnp"], pcb, False),
        ("pcb_dnp_sketch", ["-l", "F.Fab", "--sdnp"], pcb, False),
        ("pcb_dnp_cross", ["-l", "F.Fab", "--cdnp"], pcb, False),
        ("pcb_negative", ["-l", "F.Cu", "--negative"], pcb, False),
        ("pcb_bw", ["-l", "F.Cu,F.SilkS", "--black-and-white"], pcb, False),
        ("pcb_theme_classic", ["-l", "F.Cu,F.SilkS", "--theme", "KiCad Classic"], pcb, False),
        ("pcb_drill_0", ["-l", "F.Cu", "--drill-shape-opt", "0"], pcb, False),
        ("pcb_drill_1", ["-l", "F.Cu", "--drill-shape-opt", "1"], pcb, False),
        ("pcb_drill_2", ["-l", "F.Cu", "--drill-shape-opt", "2"], pcb, False),
        ("pcb_twc", ["-l", "F.Cu", "-C", "0.05"], pcb, False),
        ("pcb_xy_scale", ["-l", "F.Cu", "-X", "0.95", "-Y", "1.05"], pcb, False),
        ("pcb_force_a4", ["-l", "F.Cu", "--force-a4"], pcb, False),
        ("pcb_scale_auto", ["-l", "F.Cu", "--scale", "0"], pcb, False),
        ("pcb_scale_2", ["-l", "F.Cu", "--scale", "2"], pcb, False),
        ("pcb_define_var", ["-l", "F.Cu", "--ibt", "-D", "REV=99"], pcb, False),
        ("pcb_check_zones", ["-l", "F.Cu,B.Cu", "--check-zones"], pcb, False),
        ("pcb_err_unknown_flag", ["--bogus-flag", "-l", "F.Cu"], pcb, False),
        ("pcb_err_missing_input", ["-l", "F.Cu"], None, False),
        ("pcb_err_missing_file", ["-l", "F.Cu"], "/nonexistent/board.kicad_pcb", False),
        ("pcb_err_bad_layer", ["-l", "NotALayer"], pcb, False),
        ("pcb_err_bad_drill", ["-l", "F.Cu", "--drill-shape-opt", "9"], pcb, False),
    ]
    if Path(var_pcb).exists():
        pcb_cases.append(("pcb_variant_v1", ["-l", "F.Fab,F.SilkS", "--variant", "v1"], var_pcb, False))

    sch_cases = [
        ("sch_default", [], sch, False),
        ("sch_bw", ["--black-and-white"], sch, False),
        ("sch_no_sheet", ["--exclude-drawing-sheet"], sch, False),
        ("sch_no_bg", ["--no-background-color"], sch, False),
        ("sch_theme_classic", ["--theme", "KiCad Classic"], sch, False),
        ("sch_pages_1", ["--pages", "1"], sch, False),
        ("sch_pages_1_2", ["--pages", "1,2"], sch, False),
        ("sch_define_var", ["-D", "TESTVAR=HELLO"], sch, False),
        ("sch_hop_over", ["--draw-hop-over"], sch, False),
        ("sch_default_font", ["--default-font", "KiCad Font"], sch, False),
        ("sch_err_unknown_flag", ["--bogus-flag"], sch, False),
        ("sch_err_missing_input", [], None, False),
        ("sch_err_missing_file", [], "/nonexistent/sheet.kicad_sch", False),
    ]
    if Path(var_sch).exists():
        sch_cases.append(("sch_variant_v1", ["--variant", "v1"], var_sch, False))

    passed = 0
    failed = []
    for name, extra, inp, sf in pcb_cases:
        st, why = run_case(cli_abs, "pcb", extra, inp, sf)
        if st == "diff":
            failed.append((name, why))
        else:
            passed += 1
    for name, extra, inp, sf in sch_cases:
        st, why = run_case(cli_abs, "sch", extra, inp, sf)
        if st == "diff":
            failed.append((name, why))
        else:
            passed += 1
    return passed, failed


def run_corpus(cli_abs: str, jobs: int, show: int):
    ref = ref_root()
    pcbs = []
    schs = []
    for sub in ("demos", "qa/data"):
        base = ref / sub
        if not base.exists():
            continue
        pcbs.extend(sorted(base.rglob("*.kicad_pcb")))
        for pro in sorted(base.rglob("*.kicad_pro")):
            s = pro.with_suffix(".kicad_sch")
            if s.is_file():
                schs.append(s)

    def check_pcb(p):
        return (p, run_case(cli_abs, "pcb", ["-l", "F.Cu,F.SilkS,Edge.Cuts", "--mode-multi"], str(p), False))

    def check_sch(s):
        return (s, run_case(cli_abs, "sch", [], str(s), False))

    pcb_ok = pcb_ord = pcb_fail = 0
    shown = 0
    with ThreadPoolExecutor(max_workers=jobs) as pool:
        for p, (st, why) in pool.map(check_pcb, pcbs):
            if st == "diff":
                pcb_fail += 1
                if shown < show:
                    print(f"PCB DIFF {p.relative_to(ref)}: {why}")
                    shown += 1
            elif st == "order":
                pcb_ord += 1
            else:
                pcb_ok += 1
    print(f"pcb corpus: {len(pcbs)} total, {pcb_ok} same, {pcb_ord} order-only, {pcb_fail} diff")

    sch_ok = sch_ord = sch_fail = 0
    shown = 0
    with ThreadPoolExecutor(max_workers=jobs) as pool:
        for s, (st, why) in pool.map(check_sch, schs):
            if st == "diff":
                sch_fail += 1
                if shown < show:
                    print(f"SCH DIFF {s.relative_to(ref)}: {why}")
                    shown += 1
            elif st == "order":
                sch_ord += 1
            else:
                sch_ok += 1
    print(f"sch corpus: {len(schs)} total, {sch_ok} same, {sch_ord} order-only, {sch_fail} diff")
    return pcb_fail + sch_fail


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("cli")
    ap.add_argument("--options-only", action="store_true")
    ap.add_argument("--corpus-only", action="store_true")
    ap.add_argument("--jobs", type=int, default=4)
    ap.add_argument("--show", type=int, default=15)
    args = ap.parse_args()
    cli_abs = str(Path(args.cli).resolve())

    bad = 0
    if not args.corpus_only:
        passed, failed = run_options(cli_abs)
        print(f"options: {passed}/{passed + len(failed)} passed")
        for name, why in failed:
            print(f"OPT DIFF {name}: {why}")
        bad += len(failed)
    if not args.options_only:
        bad += run_corpus(cli_abs, args.jobs, args.show)
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
