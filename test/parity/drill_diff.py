"""Compare native Excellon, Gerber drill, tenting and report files line for line, excluding producer and timestamps."""
import difflib
import re
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from compare_parity import BOARDS, ORACLE_CLI


SPAN_CASES = ("issue10697", "issue18142", "padstacks", "via_stacks")

ERROR_CASES = (
    ("bad_format", ["--format", "bogus"]),
    ("bad_origin", ["--drill-origin", "bogus"]),
    ("bad_zeros", ["--excellon-zeros-format", "bogus"]),
    ("bad_oval", ["--excellon-oval-format", "bogus"]),
    ("bad_units", ["--excellon-units", "mils"]),
    ("bad_map_fmt", ["--generate-map", "--map-format", "bogus"]),
    ("bad_prec", ["--format", "gerber", "--gerber-precision", "7"]),
    ("bad_prec_str", ["--format", "gerber", "--gerber-precision", "abc"]),
    ("missing_board", []),
)


def check_errors(cli, sample_board):
    failures = 0
    env = {k: v for k, v in os.environ.items() if not k.startswith("BLOOD_KICAD")}
    env["BLOOD_KICAD_NO_BRIDGE"] = "1"
    with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as tmp:
        for name, opts in ERROR_CASES:
            ko, bo = Path(tmp)/f"k_{name}", Path(tmp)/f"b_{name}"
            ko.mkdir(); bo.mkdir()
            inp = str(Path(tmp)/"missing.kicad_pcb") if name == "missing_board" else str(sample_board)
            kr = subprocess.run([ORACLE_CLI, "pcb", "export", "drill", *opts, "-o", str(ko)+"/", inp],
                                capture_output=True, text=True)
            br = subprocess.run([cli, "pcb", "export", "drill", *opts, "-o", str(bo)+"/", inp],
                                capture_output=True, text=True, env=env)
            kf, bf = sorted(p.name for p in ko.iterdir()), sorted(p.name for p in bo.iterdir())
            ok = (kr.returncode == br.returncode and kf == bf and kr.stderr.strip() == br.stderr.strip())
            if not ok:
                print(f"ERR_DIFF {name}: rc={kr.returncode}/{br.returncode} files={kf}/{bf} "
                      f"err={kr.stderr.strip()!r}/{br.stderr.strip()!r}")
                failures += 1
    print(f"errors {len(ERROR_CASES) - failures} / {len(ERROR_CASES)}")
    return failures


def export(cli, board, options, dest):
    dest.mkdir()
    env = os.environ.copy()
    env.pop("BLOOD_KICAD_BRIDGE", None)
    env["BLOOD_KICAD_NO_BRIDGE"] = "1"
    report = ["--generate-report"]
    if "--excellon-separate-th" in options:
        report += ["--report-path", dest/"custom.rpt"]
    subprocess.run([cli, "pcb", "export", "drill", *options, *report, "-o", str(dest) + "/", board],
                   check=True, stdout=subprocess.DEVNULL, env=env)
    return {p.name: [re.sub(rb"(?<= date )\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(?:[+-]\d\d:\d\d|Z)?", b"DATE", line) for line in p.read_bytes().splitlines(keepends=True)
                     if not line.startswith((b"; DRILL file ", b"; #@! TF.CreationDate,", b"Created on ",
                                             b"%TF.CreationDate,"))]
            for p in dest.iterdir()}


def check(cli, board, options):
    with tempfile.TemporaryDirectory() as tmp:
        expected = export(ORACLE_CLI, board, options, Path(tmp)/"oracle")
        actual = export(cli, board, options, Path(tmp)/"native")
        assert expected and expected.keys() == actual.keys(), (expected.keys(), actual.keys())
        for name, lines in expected.items():
            if lines != actual[name]:
                diff = difflib.diff_bytes(difflib.unified_diff, lines, actual[name], n=1)
                print(name, options, b"".join(diff).decode()[:550])
                return False
    return True


if __name__ == "__main__":
    cli = sys.argv[1]
    errors_only = "--errors-only" in sys.argv[2:]
    failures = 0
    ref_root = next((p/".ref/Backplane_KiCad" for p in Path(__file__).resolve().parents if (p/".ref/Backplane_KiCad").is_dir()), None)
    fixtures = ref_root/"qa/data/pcbnew" if ref_root else Path(__file__).resolve().parents[2]/".ref/Backplane_KiCad/qa/data/pcbnew"
    sample = ref_root/"demos/complex_hierarchy/complex_hierarchy.kicad_pcb" if ref_root else fixtures/"issue10697.kicad_pcb"
    failures += check_errors(cli, sample)
    if errors_only:
        sys.exit(bool(failures))
    for name, board, _ in BOARDS:
        passed = 0
        for units in ("mm", "in"):
            for zeros in ("decimal", "keep", "suppressleading", "suppresstrailing"):
                for split in (False, True):
                    args = ["--excellon-units", units, "--excellon-zeros-format", zeros]
                    if split:
                        args.extend(["--excellon-separate-th", "--drill-origin", "plot",
                                     "--excellon-mirror-y", "--excellon-oval-format", "route"])
                    if zeros == "keep" and split:
                        args.append("--excellon-min-header")
                    passed += check(cli, board, args)
        for precision in ("5", "6"):
            for tent in (False, True):
                args = ["--format", "gerber", "--gerber-precision", precision]
                if tent:
                    args.extend(["--generate-tenting", "--drill-origin", "plot"])
                passed += check(cli, board, args)
        print(name, passed, "/ 20")
        failures += 20 - passed
    for stem in SPAN_CASES:
        for fmt in ("excellon", "gerber"):
            ok = check(cli, fixtures/f"{stem}.kicad_pcb", ["--format", fmt, "--generate-tenting"])
            print(stem, fmt, ok)
            failures += not ok
    sys.exit(bool(failures))
