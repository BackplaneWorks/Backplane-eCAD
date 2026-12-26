#!/usr/bin/env python3
"""Differential parity check for `sch export python-bom`: blood-kicad-cli vs KiCad 17.4.

Usage:
  python_bom_diff.py CLI [SCHEMATIC.kicad_sch | FOLDER ...] [--jobs N] [--show N] [--skip-options]

Without paths: runs all root schematics that have a sibling `.kicad_pro` in
`.ref/Backplane_KiCad/demos` and `.ref/Backplane_KiCad/qa/data`, plus CLI option
and error checks (default `<stem>-bom.xml`, directory `-o`, `--output=`, unknown
flag, missing input, missing schematic).
"""
import argparse
import difflib
import os
import re
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
ORACLE = os.environ.get("KICAD_CLI") or str(
    Path.home() / ".backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli"
)
SHARE = Path(ORACLE).resolve().parent.parent / "share/kicad"
ENV = {k: v for k, v in os.environ.items() if k != "BLOOD_KICAD_BRIDGE"}
ENV["BLOOD_KICAD_NO_BRIDGE"] = "1"
ENV.setdefault("KICAD_STOCK_DATA_HOME", str(SHARE))
for _k in ("symbol", "footprint", "template"):
    ENV.setdefault(f"KICAD10_{_k.upper()}_DIR", str(SHARE / (_k if _k == "template" else _k + "s")))

DATE_RE = re.compile(r"<date>\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d</date>")


def undated(text: str) -> str:
    return DATE_RE.sub("<date></date>", text, count=1)


def discover_schematics(args_paths):
    if args_paths:
        out = []
        for raw in args_paths:
            p = Path(raw)
            if p.is_file():
                out.append(p)
            elif p.is_dir():
                for pro in sorted(p.rglob("*.kicad_pro")):
                    sch = pro.with_suffix(".kicad_sch")
                    if sch.is_file():
                        out.append(sch)
        return out
    ref = ROOT / ".ref/Backplane_KiCad"
    if not ref.exists():
        ref = ROOT.parents[1] / ".ref/Backplane_KiCad"
    out = []
    for sub in ("demos", "qa/data"):
        base = ref / sub
        if not base.exists():
            continue
        for pro in sorted(base.rglob("*.kicad_pro")):
            sch = pro.with_suffix(".kicad_sch")
            if sch.is_file():
                out.append(sch)
    return out


def run_one(cli: str, sch: Path):
    with tempfile.TemporaryDirectory(prefix="pybom-", dir=os.environ.get("TMPDIR")) as tmp:
        tmp_p = Path(tmp)
        ref_out = tmp_p / "ref.xml"
        got_out = tmp_p / "got.xml"
        ref = subprocess.run(
            [ORACLE, "sch", "export", "python-bom", "-o", str(ref_out), str(sch)],
            capture_output=True, text=True, env=ENV, timeout=120,
        )
        got = subprocess.run(
            [cli, "sch", "export", "python-bom", "-o", str(got_out), str(sch)],
            capture_output=True, text=True, env=ENV, timeout=120,
        )
        if ref.returncode != 0:
            if got.returncode == ref.returncode and not got_out.exists():
                return ("refused", sch, "")
            return ("diff", sch, f"ref rc={ref.returncode}, got rc={got.returncode}")
        if got.returncode != 0 or not got_out.exists():
            return ("diff", sch, f"got rc={got.returncode}: {(got.stderr or got.stdout).strip()[:160]}")
        ref_xml = undated(ref_out.read_text(errors="replace"))
        got_xml = undated(got_out.read_text(errors="replace"))
        if ref_xml == got_xml:
            return ("same", sch, "")
        diff = "".join(
            difflib.unified_diff(
                ref_xml.splitlines(True), got_xml.splitlines(True),
                fromfile="17.4", tofile="blood", n=1,
            )
        )
        return ("diff", sch, diff[:600])


def strip_wx_timestamps(text: str) -> str:
    lines = []
    for line in text.splitlines():
        if re.match(r"^\d{1,2}:\d\d:\d\d(\s+[AP]M)?:\s+", line):
            continue
        lines.append(line)
    return "\n".join(lines).strip()


def run_options(cli: str, sch: Path):
    cli_abs = str(Path(cli).resolve())
    sch_abs = str(sch.resolve())
    passed = 0
    failed = []
    with tempfile.TemporaryDirectory(prefix="pybom-opts-", dir=os.environ.get("TMPDIR")) as tmp:
        tmp_p = Path(tmp)
        cases = [
            ("default_name", [], f"{sch.stem}-bom.xml"),
            ("dir_out", ["-o", "sub"], f"sub/{sch.stem}-bom.xml"),
            ("rel_out", ["-o", "custom.xml"], "custom.xml"),
            ("eq_out", ["--output=eq.xml"], "eq.xml"),
            ("project_var", ["-o", "${PROJECTNAME}.xml"], f"{sch.stem}.xml"),
            ("blocked_dir", ["-o", "blocked/name.xml"], None),
            ("short_eq", ["-o=short.xml"], None),
            ("unknown_flag", ["--bogus-flag"], None),
            ("missing_input", [], None),
            ("missing_file", [], None),
        ]
        for name, extra, expected_rel in cases:
            rdir = tmp_p / f"ref_{name}"
            gdir = tmp_p / f"got_{name}"
            rdir.mkdir()
            gdir.mkdir()
            if name == "dir_out":
                (rdir / "sub").mkdir()
                (gdir / "sub").mkdir()
            if name == "blocked_dir":
                (rdir / "blocked").write_text("x")
                (gdir / "blocked").write_text("x")
            if name == "missing_input":
                cmd_tail = []
            elif name == "missing_file":
                cmd_tail = [str(tmp_p / "does_not_exist.kicad_sch")]
            else:
                cmd_tail = [*extra, sch_abs]
            ref = subprocess.run(
                [ORACLE, "sch", "export", "python-bom", *cmd_tail],
                cwd=rdir, capture_output=True, text=True, env=ENV, timeout=60,
            )
            got = subprocess.run(
                [cli_abs, "sch", "export", "python-bom", *cmd_tail],
                cwd=gdir, capture_output=True, text=True, env=ENV, timeout=60,
            )
            ok = ref.returncode == got.returncode
            detail = f"rc ref={ref.returncode} got={got.returncode}"
            if ok and expected_rel is not None:
                rf = rdir / expected_rel
                gf = gdir / expected_rel
                if not rf.exists() or not gf.exists():
                    ok = False
                    detail = f"missing expected file {expected_rel}"
                elif undated(rf.read_text(errors="replace")) != undated(gf.read_text(errors="replace")):
                    ok = False
                    detail = f"xml mismatch on {expected_rel}"
                elif ref.stdout.strip() != got.stdout.strip():
                    ok = False
                    detail = f"stdout mismatch: ref={ref.stdout!r} got={got.stdout!r}"
            elif ok:
                ref_out = strip_wx_timestamps(ref.stdout)
                got_out = strip_wx_timestamps(got.stdout)
                ref_err = strip_wx_timestamps(ref.stderr)
                got_err = strip_wx_timestamps(got.stderr)
                if ref_out != got_out or ref_err != got_err:
                    ok = False
                    detail = f"msg mismatch: out ref={ref_out!r} got={got_out!r}; err ref={ref_err!r} got={got_err!r}"
            if ok:
                passed += 1
            else:
                failed.append((name, detail))
    return passed, failed


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("cli")
    ap.add_argument("paths", nargs="*")
    ap.add_argument("--jobs", type=int, default=4)
    ap.add_argument("--show", type=int, default=10)
    ap.add_argument("--skip-options", action="store_true")
    args = ap.parse_args()

    schematics = discover_schematics(args.paths)
    if not schematics:
        print("no schematics found", file=sys.stderr)
        sys.exit(2)

    same = refused = diffs = 0
    shown = 0
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        for status, sch, detail in pool.map(lambda s: run_one(args.cli, s), schematics):
            if status == "same":
                same += 1
            elif status == "refused":
                refused += 1
            else:
                diffs += 1
                if shown < args.show:
                    print(f"DIFF {sch}:\n{detail}\n")
                    shown += 1
    print(f"corpus: {len(schematics)} total, {same} same, {refused} refused-by-both, {diffs} diff")

    opt_fail = 0
    if not args.skip_options:
        sample = ROOT / ".ref/Backplane_KiCad/demos/complex_hierarchy/complex_hierarchy.kicad_sch"
        if not sample.exists():
            sample = schematics[0]
        passed, failed = run_options(args.cli, sample)
        opt_fail = len(failed)
        print(f"options: {passed}/{passed + opt_fail} passed")
        for name, detail in failed:
            print(f"OPT DIFF {name}: {detail}")

    sys.exit(1 if (diffs or opt_fail) else 0)


if __name__ == "__main__":
    main()
