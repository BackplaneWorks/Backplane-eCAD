"""Compare stock STEP parts using the released Edgeberry board and its external faceplate."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from shapes_with_parts import reader_in
from solid_layers import paired, solids


def winding_diagnostic(reader, files):
    # A periodic shift can change the default quadrature. Report a second
    # measurement alongside the original result, never in place of it.
    groups = []
    for filename in files:
        output = subprocess.check_output([reader, "--solids-gk", filename], text=True)
        rows = [list(map(float, row.split()[1:])) for row in output.splitlines()
                if row.startswith("SOLID ")]
        groups.append([row for row in rows if abs(row[0]) >= 1])
    missing, box, mass = paired(groups[1], groups[0])
    if not groups[0] or missing:
        raise ValueError("unmatched solids in the second measurement")
    return f"Gauss-Kronrod >= 1 mm³: bounds {box[0]:.6g}, relative volume {mass[0]:.6g}"


def check(reader, template, model, commands, work):
    with tempfile.TemporaryDirectory(dir=work) as temp:
        folder = Path(temp)
        board = folder / template.name
        shutil.copyfile(template, board)
        slot = folder / "faceplate"
        slot.mkdir()
        shutil.copyfile(model, slot / "Edgeberry_Hardware_Cartridge_faceplate.step")
        # The template also names a stock header. Keep that out of both exports.
        env = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1", HOME=temp)
        env.pop("KICAD_CLI", None)
        for version in range(6, 12):
            env[f"KICAD{version}_3DMODEL_DIR"] = str(slot)
        results = []
        files = []
        errors = []
        for name, command in commands:
            dest = folder / (name + ".brep")
            proc = subprocess.run([command, "pcb", "export", "brep", "--no-board-body",
                                   "-f", "-o", dest, board], cwd=temp, env=env,
                                  capture_output=True, text=True, timeout=480)
            if proc.returncode or not dest.is_file():
                return f"{name} refused ({proc.returncode}) {(proc.stdout + proc.stderr)[-400:]}"
            items, bad = solids(reader, dest)
            if not any(items.values()):
                return f"{name} has no readable shapes"
            if bad:
                errors.append(f"{name} invalid shapes: {bad}")
            files.append(dest)
            results.append(items)
        for kind in results[0]:
            unmatched, bounds, volume = paired(results[1][kind], results[0][kind])
            if not unmatched and kind == "SOLID":
                main = [[x for x in result[kind] if abs(x[0]) >= 1] for result in results]
                missing, box, mass = paired(main[1], main[0])
                print(f"{model.name} solids >= 1 mm³: {len(main[0])}, unmatched {len(missing)}, "
                      f"bounds {box[0]:.6g}, relative volume {mass[0]:.6g}", flush=True)
                if mass[0] > 0.0001 and not missing:
                    print(model.name, winding_diagnostic(reader, files), flush=True)
            # Apply the same thresholds to every solid including fine lettering.
            if unmatched or bounds[0] > 0.0005 or volume[0] > 0.0001:
                errors.append(f"{kind} unmatched {len(unmatched)}, bounds {bounds[0]}, relative size {volume[0]}")
    return ", ".join(errors)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ours", type=Path)
    parser.add_argument("release", type=Path, help="KiCad distribution root")
    parser.add_argument("models", nargs="+", type=Path)
    args = parser.parse_args()
    root = args.release.resolve()
    template = next((root / "share/kicad/template/Edgeberry_Cartridge").glob("*.kicad_pcb"))
    commands = [("KiCad", root / "bin/kicad-cli"), ("Backplane-eCAD", args.ours.resolve())]
    failures = 0
    with tempfile.TemporaryDirectory() as temp:
        work = Path(temp).resolve()
        reader = reader_in(work)
        for model in args.models:
            why = check(reader, template, model, commands, work)
            failures += bool(why)
            print(model.name, why or "same", flush=True)
    return int(failures > 0)


if __name__ == "__main__":
    raise SystemExit(main())
