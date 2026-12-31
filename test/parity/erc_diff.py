#!/usr/bin/env python3
"""Differential parity checker for `sch erc` against live KiCad 17.4 (`BLOOD_KICAD_NO_BRIDGE=1`).

Usage:
  python3 test/parity/erc_diff.py BLOOD_CLI --options [SCHEMATIC.kicad_sch]
  python3 test/parity/erc_diff.py BLOOD_CLI --corpus
  python3 test/parity/erc_diff.py BLOOD_CLI SCHEMATIC.kicad_sch ...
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

DEFAULT_ORACLE = os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli")


def find_ref_root() -> Path:
    for p in Path(__file__).resolve().parents:
        if (p / ".ref/Backplane_KiCad").is_dir():
            return p / ".ref/Backplane_KiCad"
    raise RuntimeError("could not locate .ref/Backplane_KiCad")


def make_env(kicad_cli: str) -> dict:
    env = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1")
    env.pop("BLOOD_KICAD_BRIDGE", None)
    # Match KiCad oracle's bundled symbol/footprint libraries so lib_symbol_mismatch compares identical stock libraries.
    share = Path(kicad_cli).resolve().parent.parent / "share/kicad"
    if share.is_dir():
        env["KICAD_STOCK_DATA_HOME"] = str(share)
    return env


def norm_erc_json(path: str) -> dict:
    data = json.loads(Path(path).read_text())
    out = {}
    for sh in data.get("sheets", []):
        vs = Counter()
        for v in sh.get("violations", []):
            items = tuple(sorted(
                (it.get("description", ""), round(it.get("pos", {}).get("x", 0.0), 3), round(it.get("pos", {}).get("y", 0.0), 3))
                for it in v.get("items", [])
            ))
            vs[(v.get("type"), v.get("severity"), v.get("excluded", False), items)] += 1
        out[sh.get("path", "")] = vs
    return out


def select_findings(report, kind, include=True):
    return {sheet: Counter({key: n for key, n in items.items() if (key[0] == kind) == include})
            for sheet, items in report.items()}


def matches_bus_rules(released, native, newer):
    rule = "bus_to_bus_conflict"
    return (select_findings(released, rule, False) == select_findings(native, rule, False)
            and select_findings(native, rule) == select_findings(newer, rule))


def reference_report(exe, sch, env, out):
    out.unlink(missing_ok=True)
    subprocess.run([exe, "sch", "erc", "--format", "json", "--severity-all",
                    "-o", str(out), str(sch)], check=True, capture_output=True, env=env)
    return norm_erc_json(out)


def compare_one(blood_cli: str, kicad_cli: str, sch: Path, env: dict, bus_oracle=None):
    with tempfile.TemporaryDirectory(prefix="erc-diff-", dir=os.environ.get("BP_TMP")) as tmp:
        ko, bo = os.path.join(tmp, "k.json"), os.path.join(tmp, "b.json")
        kr = subprocess.run([kicad_cli, "sch", "erc", "--format", "json", "--severity-all", "-o", ko, str(sch)],
                            capture_output=True, text=True, env=env)
        br = subprocess.run([blood_cli, "sch", "erc", "--format", "json", "--severity-all", "-o", bo, str(sch)],
                            capture_output=True, text=True, env=env)
        if kr.returncode != br.returncode:
            return (sch, f"rc k={kr.returncode} b={br.returncode}")
        if kr.returncode != 0:
            return (sch, "BOTH_ERR")
        try:
            kn, bn = norm_erc_json(ko), norm_erc_json(bo)
        except Exception as e:
            return (sch, f"json_err: {e}")
        if kn != bn:
            ks, bs = set(kn), set(bn)
            if ks != bs:
                return (sch, f"sheets k={sorted(ks)} b={sorted(bs)}")
            if bus_oracle and select_findings(kn, "bus_to_bus_conflict", False) == select_findings(bn, "bus_to_bus_conflict", False):
                newer = reference_report(bus_oracle, sch, env, Path(tmp) / "new.json")
                if matches_bus_rules(kn, bn, newer):
                    return (sch, "KICAD11_BUS")
            # On a net with several undriven pins KiCad can mark different
            # pins on successive runs. Require an exact whole-report match.
            if select_findings(kn, "power_pin_not_driven", False) == select_findings(bn, "power_pin_not_driven", False):
                for _ in range(8):
                    if reference_report(kicad_cli, sch, env, Path(tmp) / "retry.json") == bn:
                        return (sch, "REPEATED_MARKER")
            for s in sorted(ks):
                if kn[s] != bn[s]:
                    ok_ = list((kn[s] - bn[s]).items())[:1]
                    ob_ = list((bn[s] - kn[s]).items())[:1]
                    return (sch, f"sheet {s}: -k={ok_} +b={ob_}")
        return (sch, None)


def collect_corpus() -> list[Path]:
    ref = find_ref_root()
    all_schs = sorted(list((ref / "demos").rglob("*.kicad_sch")) + list((ref / "qa").rglob("*.kicad_sch")))
    by_dir: dict[Path, list[Path]] = {}
    for p in all_schs:
        by_dir.setdefault(p.parent, []).append(p)
    roots: list[Path] = []
    for d, ps in sorted(by_dir.items()):
        pros = {p.stem for p in d.glob("*.kicad_pro")}
        picked = [p for p in ps if p.stem in pros]
        roots.extend(picked if picked else ps)
    return roots


def run_options(blood_cli: str, kicad_cli: str, sch: str, env: dict) -> int:
    sch = os.path.abspath(sch)
    ok = 0
    with tempfile.TemporaryDirectory(prefix="erc-opt-", dir=os.environ.get("BP_TMP")) as tmp:
        cases = [
            ("default_rpt", [sch]),
            ("json_mm", ["--format", "json", "--units", "mm", "-o", "a.json", sch]),
            ("json_in", ["--format", "json", "--units", "in", "-o", "a.json", sch]),
            ("json_mils", ["--format", "json", "--units", "mils", "-o", "a.json", sch]),
            ("rpt_in", ["--format", "report", "--units", "in", "-o", "a.rpt", sch]),
            ("rpt_mils", ["--format", "report", "--units", "mils", "-o", "a.rpt", sch]),
            ("sev_err", ["--format", "json", "--severity-error", "-o", "a.json", sch]),
            ("sev_warn", ["--format", "json", "--severity-warning", "-o", "a.json", sch]),
            ("sev_excl", ["--format", "json", "--severity-exclusions", "-o", "a.json", sch]),
            ("sev_all", ["--format", "json", "--severity-all", "-o", "a.json", sch]),
            ("exit_viol", ["--format", "json", "--exit-code-violations", "-o", "a.json", sch]),
            ("bad_fmt", ["--format", "xml", "-o", "a.json", sch]),
            ("bad_units", ["--units", "cm", "-o", "a.json", sch]),
            ("missing_sch", ["-o", "a.rpt", os.path.join(tmp, "nope.kicad_sch")]),
        ]
        for name, argv in cases:
            res = []
            for tag, exe in [("k", kicad_cli), ("b", blood_cli)]:
                d = os.path.join(tmp, f"{name}_{tag}")
                os.makedirs(d)
                r = subprocess.run([exe, "sch", "erc", *argv], cwd=d, capture_output=True, text=True, env=env)
                files = sorted(os.listdir(d))
                fp = os.path.join(d, files[0]) if files else ""
                res.append((r.returncode, files, fp))
            (krc, kf, kfp), (brc, bf, bfp) = res
            why = []
            if krc != brc:
                why.append(f"rc k={krc} b={brc}")
            if kf != bf:
                why.append(f"files k={kf} b={bf}")
            elif krc == 0 and kfp:
                if kfp.endswith(".json"):
                    if norm_erc_json(kfp) != norm_erc_json(bfp):
                        why.append("json content differs")
                else:
                    kl = [l for l in Path(kfp).read_text().splitlines() if not l.startswith(("ERC report (", "Source:"))]
                    bl = [l for l in Path(bfp).read_text().splitlines() if not l.startswith(("ERC report (", "Source:"))]
                    if kl != bl:
                        why.append(f"rpt lines differ (k={len(kl)} b={len(bl)})")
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
    ap.add_argument("schematics", nargs="*")
    ap.add_argument("--options", action="store_true", help="Run CLI option/report/error parity suite")
    ap.add_argument("--corpus", action="store_true", help="Run full KiCad demo + QA root schematic corpus")
    ap.add_argument("--kicad-cli", default=os.environ.get("KICAD_CLI", DEFAULT_ORACLE))
    ap.add_argument("-j", "--jobs", type=int, default=8)
    ap.add_argument("--bus-oracle", default=os.getenv("KICAD11_ERC_CLI"),
                    help="KiCad 11 CLI for bus conflicts only. Other findings must match 17.4.")
    args = ap.parse_args()
    if args.bus_oracle:
        version = subprocess.check_output([args.bus_oracle, "version"], text=True).strip()
        if not version.startswith("11."):
            ap.error(f"Expected a KiCad 11 bus oracle, got {version}")
        print("Bus oracle", version)

    env = make_env(args.kicad_cli)
    if args.options:
        sample = args.schematics[0] if args.schematics else str(
            find_ref_root() / "demos/complex_hierarchy/complex_hierarchy.kicad_sch"
        )
        return run_options(args.blood_cli, args.kicad_cli, sample, env)

    schs = collect_corpus() if args.corpus else [Path(s) for s in args.schematics]
    if not schs:
        ap.error("pass schematics, --corpus, or --options")

    passed = both_err = 0
    separate = Counter()
    fails = []
    with ThreadPoolExecutor(max_workers=args.jobs) as ex:
        for p, res in ex.map(lambda s: compare_one(args.blood_cli, args.kicad_cli, s, env, args.bus_oracle), schs):
            if res is None:
                passed += 1
            elif res in ("KICAD11_BUS", "REPEATED_MARKER"):
                separate[res] += 1
                print(res, p)
            elif res == "BOTH_ERR":
                both_err += 1
            else:
                fails.append((p, res))
    for p, msg in fails[:25]:
        print(f"FAIL {p}: {msg}")
    print(f"ERC corpus: {passed} direct, {separate['KICAD11_BUS']} KiCad 11 bus, {separate['REPEATED_MARKER']} repeated, {both_err} both_err, {len(fails)} failed (of {len(schs)})")
    return 0 if not fails else 1


if __name__ == "__main__":
    sys.exit(main())
