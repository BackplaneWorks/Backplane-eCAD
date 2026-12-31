"""Compare personal template columns in a fresh KiCad profile on a stock schematic."""
import csv
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from netlist_diff import undated


def check_variants(cli, oracle, schematic, root, env):
    fields = "Reference,Value,XNotAField,${XNOTAFIELD},${UNDEF},${VARIANT}"
    for variant, value in (("Variant 1", "10K_V1"), ("Variant2", "10K_V2")):
        for kind in ("bom", "kicadsexpr", "kicadxml"):
            options = ["bom", "--fields", fields] if kind == "bom" else ["netlist", "--format", kind]
            results = []
            for exe in (oracle, cli):
                dest = root / ("parts.csv" if kind == "bom" else "parts.net")
                subprocess.run([exe, "sch", "export", *options, "--variant", variant,
                                "-o", dest, schematic], check=True, env=env, timeout=300)
                if kind == "bom":
                    with dest.open(encoding="utf-8-sig", newline="") as f:
                        header, *rows = csv.reader(f)
                    assert header[2:4] == ["XNotAField", "XNOTAFIELD"], header
                    assert any(row[:2] == ["R1", value] for row in rows), variant
                    assert all(row[2:] == ["", "", "${UNDEF}", variant] for row in rows), rows
                    results.append(dest.read_bytes())
                else:
                    results.append(undated(dest.read_text(encoding="utf-8")))
                dest.unlink()
            assert results[0] and results[0] == results[1], (variant, kind)
            print("Matched", variant, kind, flush=True)


def main(cli, oracle, schematic, variants):
    with tempfile.TemporaryDirectory(dir=os.getenv("BP_TMP")) as folder:
        root = Path(folder)
        cfg = root / "10.99"
        cfg.mkdir()
        env = dict(os.environ, KICAD_CONFIG_HOME=folder, BLOOD_KICAD_NO_BRIDGE="1")
        env.pop("BLOOD_KICAD_BRIDGE", None)
        for names in ([], ["User Stock", "XNotAField"], ["Stock Ω", "MPN", "mpn", "MPN"]):
            text = "(templatefields" + "".join(
                f'(field (name "{name}") visible)' for name in names) + ")"
            (cfg / "kicad_common.json").write_text(json.dumps(
                {"fields": {"template_field_names": text}}, ensure_ascii=False), encoding="utf-8")
            results = []
            for exe, name in ((oracle, "reference"), (cli, "native")):
                dest = root / (name + ".csv")
                subprocess.run([exe, "sch", "export", "bom", "--fields", "*",
                                "-o", dest, schematic], check=True, env=env, timeout=60)
                results.append(dest.read_bytes())
                dest.unlink()
            header = next(csv.reader(results[0].decode("utf-8-sig").splitlines()))
            if names:
                assert header[-len(set(names)):] == list(dict.fromkeys(names)), header
            assert results[0] == results[1], (header, results[1].splitlines()[0])
            if names and "XNotAField" in names:
                fields = "Reference,${User Stock},${XNOTAFIELD},${UNDEF}"
                for exe in (oracle, cli):
                    dest = root / "expanded.csv"
                    subprocess.run([exe, "sch", "export", "bom", "--fields", fields,
                                    "-o", dest, schematic], check=True, env=env, timeout=60)
                    with dest.open(encoding="utf-8-sig", newline="") as f:
                        rows = list(csv.reader(f))[1:]
                    assert rows and all(row[1:] == ["", "", "${UNDEF}"] for row in rows), rows
                    dest.unlink()
                check_variants(cli, oracle, variants, root, env)
            print("Matched", names)


if __name__ == "__main__":
    main(*sys.argv[1:])
