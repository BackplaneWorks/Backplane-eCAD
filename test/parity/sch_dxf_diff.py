#!/usr/bin/env python3
"""Compare schematic DXF filenames, layers and geometry with a companion-free CLI.

Usage: sch_dxf_diff.py BLOOD_CLI [FCC|FM1|QPP ...]
       sch_dxf_diff.py BLOOD_CLI SCHEMATIC.kicad_sch ...
       sch_dxf_diff.py BLOOD_CLI --all [-b ...]     every root schematic of KiCad's demos and tests, one line for each that differs
"""
from collections import Counter
from pathlib import Path
import os
import subprocess
import sys
import tempfile
import unicodedata

ORACLE = os.environ.get("KICAD_CLI") or str(
    Path.home() / ".backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli")
ROOT = Path(os.environ.get("KICAD_BOARDS") or Path.home() / "Documents/kicad-boards")
BOARDS = {
    "FCC": "usb-test-board/usb-test-board",
    "FM1": "MVAVE_FM1/boards/fm1_main/fm1_main",
    "QPP": "Quad_Power_Profiler/boards/quad_power_profiler/quad_power_profiler",
}


def records(path):
    with path.open() as f:
        item = []
        for key in f:
            code = int(key)
            val = next(f).strip()
            if code == 0 and item:
                yield item
                item = []
            item.append((code, val))
        if item:
            yield item


def drawing(path):
    result = Counter()
    handles = set()
    section = ""
    poly = None
    for rec in records(path):
        attrs = dict(rec)
        kind = attrs[0]
        if kind == "SECTION":
            section = attrs[2]
            if section == "HEADER":
                assert rec[rec.index((9, "$INSUNITS")) + 1] == (70, "4")
        elif kind == "ENDSEC":
            section = ""
        elif kind == "LAYER":
            result[("LAYER", attrs[2], attrs[62], attrs[6])] += 1
        elif section == "BLOCKS" and kind in ("BLOCK", "ENDBLK"):
            assert attrs[5] not in handles
            handles.add(attrs[5])
            result[(kind, attrs[5], attrs[330], attrs.get(2))] += 1
        elif section == "ENTITIES":
            assert attrs[5] not in handles
            handles.add(attrs[5])
            # Keep every DXF subclass marker, dash type, layer, width, bulge and
            # coordinate. Handles are local, drawing order follows the R-tree.
            key = tuple((k, round(float(v), 7) if 10 <= k <= 59 else v)
                        for k, v in rec if k not in (5, 330))
            if kind == "POLYLINE":
                assert poly is None
                poly = [attrs[5], key]
            elif poly:
                assert attrs[330] == poly[0]
                poly.append(key)
                if kind == "SEQEND":
                    result[tuple(poly[1:])] += 1
                    poly = None
            else:
                result[key] += 1
    assert poly is None
    return result


def pages(out):
    # macOS can return decomposed names even when the exporter passed NFC.
    files = {}
    for file in out.glob("*.dxf"):
        name = unicodedata.normalize("NFC", file.name) if sys.platform == "darwin" else file.name
        if name in files:
            raise ValueError(f"Ambiguous page names {files[name]} and {file}")
        files[name] = file
    return files


def compare(cli, board, flags):
    env = dict(os.environ)
    env.pop("BLOOD_KICAD_UNVERIFIED", None)
    env.pop("BLOOD_KICAD_BRIDGE", None)
    env["BLOOD_KICAD_NO_BRIDGE"] = "1"
    with tempfile.TemporaryDirectory() as root:
        dirs = [Path(root) / name for name in ("oracle", "blood")]
        for exe, out in zip((ORACLE, cli), dirs):
            subprocess.run([exe, "sch", "export", "dxf", *flags, "-o", str(out),
                            str(ROOT / (BOARDS[board] + ".kicad_sch"))],
                           check=True, env=env, stdout=subprocess.DEVNULL)
        outputs = [pages(out) for out in dirs]
        expected, actual = (files.keys() for files in outputs)
        assert expected and expected == actual, (expected, actual)
        total = missed = extra = 0
        for name in sorted(expected):
            ref, got = (drawing(files[name]) for files in outputs)
            total += ref.total()
            if got != ref and not (missed or extra):
                print(name, "missing", (ref-got).most_common(1), "extra", (got-ref).most_common(1))
            missed += (ref-got).total()
            extra += (got-ref).total()
        print(board, *flags, len(expected), "pages", total, "records", missed, "missing", extra, "extra")
        return not (missed or extra)


def classify(ref, lf):
    """Describe a byte difference after drawing equality and newline normalization."""
    if ref == lf:
        return "CRLF", None
    a, b = ref.splitlines(), lf.splitlines()
    largest = 0.0
    codes = set()
    if len(a) != len(b):
        return "structure", (len(a), len(b))
    for i, (left, right) in enumerate(zip(a, b)):
        if left == right:
            continue
        if not i % 2 or not 10 <= int(a[i - 1]) <= 59:
            return "sequence", (i, left, right)
        delta = abs(float(left) - float(right))
        if delta > 1e-7:
            return "sequence", (i, left, right)
        largest = max(largest, delta)
        codes.add(int(a[i - 1]))
    return "numeric", (sorted(codes), largest)


def one(cli, path, flags, differences=None):
    env = {k: v for k, v in os.environ.items() if k != "BLOOD_KICAD_BRIDGE"}
    env["BLOOD_KICAD_NO_BRIDGE"] = "1"
    with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as root:
        dirs = [Path(root) / name for name in ("oracle", "blood")]
        ran = [subprocess.run([exe, "sch", "export", "dxf", *flags, "-o", str(out), str(path)], env=env, capture_output=True, text=True, timeout=300)
               for exe, out in zip((ORACLE, cli), dirs)]
        if ran[0].returncode != ran[1].returncode:
            return f"exit {ran[0].returncode} / {ran[1].returncode} {ran[1].stderr.strip()[:120]}"
        outputs = [pages(out) for out in dirs]
        names = [files.keys() for files in outputs]
        if names[0] != names[1]:
            return f"files {sorted(names[0] ^ names[1])[:3]}"
        missed = extra = 0
        first = ""
        for name in sorted(names[0]):
            ref, got = (drawing(files[name]) for files in outputs)
            missed += (ref - got).total()
            extra += (got - ref).total()
            if ref != got and not first:
                first = f"{name} {(ref - got).most_common(1)} / {(got - ref).most_common(1)}"
        if not first and differences is not None:
            kinds = set()
            for name in names[0]:
                left, right = (files[name].read_bytes() for files in outputs)
                if left != right:
                    kind, _ = classify(left.replace(b"\r\n", b"\n"), right.replace(b"\r\n", b"\n"))
                    kinds.add(kind)
            if kinds:
                differences[path] = "+".join(sorted(kinds))
        return f"{missed} missing, {extra} extra: {first[:500]}" if first else ""


def source():
    """KiCad's source tree: $KICAD_SOURCE, else the one beside this repository."""
    if os.environ.get("KICAD_SOURCE"):
        return Path(os.environ["KICAD_SOURCE"])
    git = subprocess.run(["git", "rev-parse", "--path-format=absolute", "--git-common-dir"], capture_output=True, text=True, cwd=Path(__file__).parent)
    return Path(git.stdout.strip()).parent / ".ref/Backplane_KiCad"


def everything(cli, flags):
    from concurrent.futures import ThreadPoolExecutor
    top = source()
    all_ = sorted(p.with_suffix(".kicad_sch") for d in ("demos", "qa/data") for p in (top / d).rglob("*.kicad_pro") if p.with_suffix(".kicad_sch").exists())
    bad = 0
    differences = {}
    with ThreadPoolExecutor(int(os.environ.get("P", "3"))) as pool:
        for path, said in zip(all_, pool.map(lambda p: one(cli, p, flags, differences), all_)):
            if said:
                bad += 1
                print(f"DIFF {path.relative_to(top)} {said}", flush=True)
    for path in sorted(differences):
        print(f"{differences[path]} {path.relative_to(top)}")
    print(f"{'FAIL' if bad else 'PASS'}: {len(all_) - bad - len(differences)} of {len(all_)} the same byte for byte, {len(all_) - bad} of {len(all_)} schematics alike")
    return not bad


def run_options(cli):
    top = source()
    sch = top / "demos/complex_hierarchy/complex_hierarchy.kicad_sch"
    var_sch = top / "qa/data/cli/variants/variants.kicad_sch"
    cli_abs = str(Path(cli).resolve())
    cases = [
        ("default", sch, []),
        ("bw", sch, ["--black-and-white"]),
        ("no_sheet", sch, ["--exclude-drawing-sheet"]),
        ("theme_classic", sch, ["--theme", "KiCad Classic"]),
        ("pages_1", sch, ["--pages", "1"]),
        ("pages_1_2", sch, ["--pages", "1,2"]),
        ("define_var", sch, ["-D", "TESTVAR=HELLO"]),
        ("hop_over", sch, ["--draw-hop-over"]),
        ("default_font", sch, ["--default-font", "KiCad Font"]),
        ("err_unknown_flag", sch, ["--bogus-flag"]),
        ("err_missing_file", Path("/nonexistent/sheet.kicad_sch"), []),
    ]
    # This project has both crossing wires and a nonzero hop size.
    video = top / "demos/video/video.kicad_sch"
    if video.exists():
        cases.extend([("video_default", video, []),
                      ("video_hops", video, ["--draw-hop-over"])])
    if var_sch.exists():
        cases.append(("variant_v1", var_sch, ["--variant", "v1"]))
    passed = 0
    failed = []
    for name, path, flags in cases:
        why = one(cli_abs, path, flags)
        if why:
            failed.append((name, why))
        else:
            passed += 1
    print(f"options: {passed}/{passed + len(failed)} passed")
    for name, why in failed:
        print(f"OPT DIFF {name}: {why}")
    return not failed


if __name__ == "__main__":
    if sys.argv[2:3] == ["--options"]:
        sys.exit(0 if run_options(sys.argv[1]) else 1)
    if sys.argv[2:3] == ["--all"]:
        sys.exit(0 if everything(sys.argv[1], sys.argv[3:]) else 1)
    if sys.argv[2:] and all(a.endswith(".kicad_sch") for a in sys.argv[2:]):
        said = {(a, *f): one(sys.argv[1], a, f) for a in sys.argv[2:] for f in ([], ["--black-and-white"])}
        for path, why in said.items():
            print("DIFF" if why else "PASS", *path, why)
        sys.exit(1 if any(said.values()) else 0)
    results = [compare(sys.argv[1], board, flags)
               for board in sys.argv[2:] or BOARDS
               for flags in ([], ["-b", "-e", "--pages", "1"],
                             ["--pages", "1,3", "--exclude-drawing-sheet"],
                             ["--black-and-white"])]
    sys.exit(0 if all(results) else 1)
