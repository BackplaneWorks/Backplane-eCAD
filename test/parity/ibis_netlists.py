#!/usr/bin/env python3
"""Compare the inline models in both CLI exports of KiCad's IBIS demo on Linux."""
import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def compare(ours, stock, sheet, fmt):
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder).resolve()
        cache = root / "cache"
        env = dict(os.environ, HOME=str(root), XDG_CACHE_HOME=str(cache),
                   KICAD_CONFIG_HOME=str(root / "config"), BLOOD_KICAD_NO_BRIDGE="1")
        env.pop("BLOOD_KICAD_BRIDGE", None)

        def export(cli, name):
            dest = root / name
            subprocess.run([cli, "sch", "export", "netlist", "--format", fmt,
                            "-o", dest, sheet], cwd=root, env=env, check=True)
            return dest.read_bytes()

        actual = export(ours, "inline.net")
        expected = export(stock, "stock.net")
        # Do not follow arbitrary includes from a deck. Only expand the six
        # files KiCad generates for this demo under the isolated cache root.
        for i in range(1, 7):
            model = cache / "kicad" / "10.99" / "ibis" / f"U{i}.cache"
            include = f'.include "{model}"\n'.encode()
            if expected.count(include) != 1 or not model.resolve().is_relative_to(cache):
                raise ValueError(f"{fmt}: expected one local include for U{i}")
            expected = expected.replace(include, model.read_bytes())
        if expected != actual:
            offset = next((n for n, (a, b) in enumerate(zip(expected, actual)) if a != b),
                          min(len(expected), len(actual)))
            raise ValueError(f"{fmt}: first difference at byte {offset}")
        print(f"{fmt}: {len(actual)} bytes identical after expanding six IBIS includes")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("ours", "stock", "kicad_source"):
        parser.add_argument(arg, type=Path)
    args = parser.parse_args()
    if not sys.platform.startswith("linux"):
        parser.error("This test relies on Linux KiCad honoring XDG_CACHE_HOME")
    demo = args.kicad_source.resolve() / "demos/simulation/ibis/ibis.kicad_sch"
    for fmt in ("spice", "spicemodel"):
        compare(args.ours.absolute(), args.stock.absolute(), demo, fmt)
