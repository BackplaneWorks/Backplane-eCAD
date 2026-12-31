"""Repeat fresh CLI launches on the same inputs and compare DXF pages and group order.

python3 repeat_order.py NATIVE KICAD_CLI KICAD_SOURCE [--repeat 20] [--all]
"""
import argparse
from collections import Counter
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile

from netlist_diff import tree
from sch_dxf_diff import classify, drawing, pages


def outer(file):
    def children(node, key):
        return [child for child in node[2] if child[0] == key]

    root = tree(file.read_text(encoding="utf8"), "kicadsexpr")
    groups, = children(root, "groups")
    group, = [g for g in children(groups, "group") if children(g, "name")[0][1] == ["OUTER"]]
    members, = children(group, "members")
    order = tuple(children(m, "uuid")[0][1][0] for m in children(members, "member"))
    assert len(order) == 2
    return order


def launch(exe, fmt, out, sheet):
    subprocess.run([exe, "sch", "export", fmt, "-o", out, sheet],
                   stdout=subprocess.DEVNULL, check=True, timeout=300)


def groups(args, tmp):
    out = tmp / "group.net"
    sheet = args.source / "qa/data/eeschema/nested_groups.kicad_sch"
    seen = set()
    for exe in (args.oracle, args.native):
        counts = Counter()
        for _ in range(args.repeat):
            launch(exe, "netlist", out, sheet)
            order = outer(out)
            out.unlink()
            counts[order] += 1
            seen.add(tuple(sorted(order)))
        print(exe.name, "OUTER", dict(counts), flush=True)
    assert len(seen) == 1


def compare(args, tmp, sheet):
    kinds = set()
    versions = [Counter(), Counter()]
    first = {}
    for index, exe in enumerate((args.oracle, args.native)):
        for _ in range(args.repeat):
            with tempfile.TemporaryDirectory(dir=tmp) as out:
                launch(exe, "dxf", out, sheet)
                files = pages(Path(out))
                assert files and (not first or files.keys() == first.keys())
                digest = hashlib.sha256()
                for name in sorted(files):
                    file = files[name]
                    data = file.read_bytes()
                    lf = data.replace(b"\r\n", b"\n")
                    digest.update(hashlib.sha256(lf).digest())
                    if name not in first:
                        first[name] = data, lf, drawing(file)
                    raw, ref, geometry = first[name]
                    if raw == data:
                        continue
                    if lf == ref:
                        kinds.add("CRLF")
                        continue
                    assert geometry == drawing(file), (sheet, name)
                    kind, details = classify(ref, lf)
                    print(sheet.stem, name, kind, details, flush=True)
                    kinds.add(kind)
                versions[index][digest.hexdigest()[:16]] += 1
    if len(versions[0]) > 1:
        kinds.add("variable-reference")
    if len(versions[1]) > 1:
        kinds.add("variable-native")
    if kinds - {"CRLF"}:
        print(sheet.stem, "reference/native", *map(dict, versions), flush=True)
    return "+".join(sorted(kinds)) or "identical"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("native", "oracle", "source"):
        parser.add_argument(arg, type=Path)
    parser.add_argument("--repeat", type=int, default=10)
    parser.add_argument("--all", action="store_true")
    args = parser.parse_args()
    if args.repeat < 2:
        parser.error("use at least two launches")
    os.environ.pop("BLOOD_KICAD_BRIDGE", None)
    with tempfile.TemporaryDirectory() as folder:
        tmp = Path(folder)
        os.environ.update(KICAD_CONFIG_HOME=str(tmp / "cfg"), BLOOD_KICAD_NO_BRIDGE="1")
        groups(args, tmp)
        sheets = [args.source / name for name in (
            "qa/data/pcbnew/issue24078/issue24078.kicad_sch",
            "demos/pic_programmer/pic_programmer.kicad_sch",
            "demos/ecc83/ecc83-pp.kicad_sch")]
        if args.all:
            sheets = sorted(p.with_suffix(".kicad_sch") for d in ("demos", "qa/data")
                            for p in (args.source / d).rglob("*.kicad_pro")
                            if p.with_suffix(".kicad_sch").is_file())
        print("DXF", Counter(compare(args, tmp, sheet) for sheet in sheets))


if __name__ == "__main__":
    main()
