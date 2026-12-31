"""Compare hierarchy inclusion against a stock CLI on the sheet-name-samples corpus."""
import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import xml.etree.ElementTree as ET

CASES = "plain back var projname projectless nested unknown lower env kiprjmod gone braces".split()


def check(cli, folder, kind):
    out = folder / "result"
    out.unlink(missing_ok=True)
    args = {"bom": ["export", "bom"], "netlist": ["export", "netlist", "--format", "kicadxml"],
            "pdf": ["export", "pdf"], "erc": ["erc", "--format", "json"]}[kind]
    run = subprocess.run([cli, "sch", *args, "-o", out, folder / "v.kicad_sch"],
                         env=dict(os.environ, BP_TRY_DIR="sub", BLOOD_KICAD_NO_BRIDGE="1"),
                         capture_output=True, text=True, timeout=40)
    if not out.exists():
        raise RuntimeError((cli, folder, kind, run.stdout, run.stderr))
    if kind == "netlist":
        data = sorted(c.attrib["ref"] for c in ET.parse(out).findall(".//comp"))
    elif kind == "pdf":
        pages = int(re.search(rb"Pages:\s+(\d+)", subprocess.check_output(["pdfinfo", out])).group(1))
        content = subprocess.check_output(["pdftotext", "-f", "2", out, "-"])
        data = pages, b"R7" in content
    elif kind == "erc":
        import json
        data = sorted((s["path"], sorted(v["type"] for v in s["violations"])) for s in json.loads(out.read_text())["sheets"])
    else:
        data = sorted(re.findall(r'\bR\d+\b', out.read_text()))
    return (run.returncode, data), run.stderr


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference")
    parser.add_argument("cli")
    parser.add_argument("samples", type=Path)
    opt = parser.parse_args()
    failures = 0
    with tempfile.TemporaryDirectory() as tmp:
        for case in CASES:
            folder = Path(tmp) / case
            if case == "projectless":
                shutil.copytree(opt.samples / "projname", folder, ignore=shutil.ignore_patterns("*.kicad_pro", "*.kicad_prl"))
            else:
                shutil.copytree(opt.samples / case, folder)
            filename = re.search(r'"Sheetfile"\s+"([^"]+)"', (folder / "v.kicad_sch").read_text())[1]
            for kind in ("bom", "netlist", "erc", "pdf"):
                expected, _ = check(opt.reference, folder, kind)
                actual, err = check(opt.cli, folder, kind)
                included = case in ("plain", "back", "var", "projname")
                if kind in ("bom", "netlist"):
                    assert ("R7" in expected[1]) == included, (case, expected)
                warned = any("warning" in line.lower() and filename in line and
                             re.search(r'\bS\b', line) for line in err.splitlines())
                ok = actual == expected and warned != included
                failures += not ok
                print(case, kind, expected, actual, "warn", warned, "OK" if ok else "FAIL", flush=True)
    print(f"{failures} failures")
    raise SystemExit(bool(failures))


if __name__ == "__main__":
    main()
