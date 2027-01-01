"""Compare raw newline conventions, independently of timestamps and plot content.

python3 export_endings.py NATIVE KICAD_CLI KICAD_SOURCE
"""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile


def endings(data, file):
    crlf = data.count(b"\r\n")
    if not data.count(b"\n") or data.count(b"\r") != crlf:
        raise ValueError(f"missing line feeds or isolated CR in {file}")
    if not crlf:
        return "LF"
    if crlf != data.count(b"\n"):
        raise ValueError(f"mixed newlines in {file}")
    return "CRLF"


def export(exe, source, kind, command, tmp):
    with tempfile.TemporaryDirectory(dir=tmp) as folder:
        root = Path(folder)
        dest = root / "out"
        if command.split()[0] in ("gerbers", "drill", "dxf"):
            dest.mkdir()
        fixture = source / f"demos/ecc83/ecc83-pp.kicad_{kind}"
        args = command.split()
        report = args[0] in ("drc", "erc")
        if not report:
            args.insert(0, "export")
        run = subprocess.run([exe.resolve(), kind, *args, "-o", dest, fixture],
                             check=True, timeout=120, stdout=subprocess.PIPE)
        files = {p.relative_to(root): endings(p.read_bytes(), p) for p in root.rglob("*") if p.is_file()}
        if not files:
            raise ValueError(f"no files for {command}")
        if report:
            files["stdout"] = endings(run.stdout, "stdout")
        return files


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("native", "oracle", "source"):
        parser.add_argument(arg, type=Path)
    args = parser.parse_args()
    os.environ.pop("BLOOD_KICAD_BRIDGE", None)
    commands = {
        "pcb": ["drc", "drc --format json", "gerbers -l F.Cu,B.Cu", "drill --generate-report", "drill --format gerber",
                "drill --generate-map --map-format dxf", "drill --generate-map --map-format svg",
                "drill --generate-map --map-format ps", "drill --generate-map --map-format gerberx2",
                "pos", "pos --format csv", "pos --format gerber --side front", "bom", "dxf -l F.Cu"],
        "sch": ["erc", "erc --format json", "netlist", "netlist --format kicadxml", "netlist --format pads",
                "netlist --format cadstar", "netlist --format orcadpcb2", "netlist --format spice",
                "netlist --format spicemodel", "netlist --format allegro", "bom", "python-bom", "dxf"],
    }
    with tempfile.TemporaryDirectory() as tmp:
        os.environ.update(KICAD_CONFIG_HOME=str(Path(tmp) / "cfg"), BLOOD_KICAD_NO_BRIDGE="1")
        for kind, cases in commands.items():
            for command in cases:
                ref, got = (export(exe, args.source, kind, command, tmp)
                            for exe in (args.oracle, args.native))
                if ref != got:
                    raise ValueError(f"{kind} {command}: expected {ref}, got {got}")
                print(kind, command, len(ref), sorted(set(ref.values())))


if __name__ == "__main__":
    main()
