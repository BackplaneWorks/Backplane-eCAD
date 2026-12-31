"""Compare stock STEP parts using the released Edgeberry board and its external faceplate."""
import argparse
import os
from concurrent.futures import ThreadPoolExecutor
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


def triangle_reader_in(work):
    reader = work / "triangles"
    source = Path(__file__).resolve().parent.parent / "step/triangles.cpp"
    subprocess.run([os.getenv("CXX", "c++"), "-std=c++17", "-O1", "-isystem",
                    os.getenv("OCCT_INCLUDE", "/usr/include/opencascade"), source, "-o", reader,
                    *["-l" + name for name in ("TKMesh", "TKTopAlgo", "TKBRep", "TKG3d", "TKG2d",
                                               "TKGeomBase", "TKGeomAlgo", "TKMath", "TKernel")]], check=True)
    return reader


def by_triangles(triangles, files, deflection=0.005):
    """Why two files differ when each solid is measured by its triangles, and a line about it.

    The volume integral says nothing for a face whose outline the model leaves open,
    and follows each error of an edge's picture on its face. Triangles close such an
    outline. Solids come in the same order in both files. An edge of ours may be
    placed no worse on its face than KiCad's, or than a tenth of a micrometre."""
    with ThreadPoolExecutor(2) as both:
        texts = list(both.map(lambda f: subprocess.check_output([triangles, f, str(deflection)], text=True), files))
    kicad, ours = ([list(map(float, line.split()[1:])) for line in text.splitlines()] for text in texts)
    if not kicad or len(kicad) != len(ours):
        return f"{len(ours)} solids for KiCad's {len(kicad)}", ""
    # A face can be so broken that nothing can be drawn of it. Where that is so in KiCad's file only, the rest cannot be compared.
    bare = sum(a[9] for a in kicad), sum(b[9] for b in ours)
    if any(b[9] > a[9] for a, b in zip(kicad, ours)):
        return f"faces without triangles: KiCad {bare[0]:g}, ours {bare[1]:g}", ""
    whole = [(a, b) for a, b in zip(kicad, ours) if a[9] <= b[9]]
    if not whole:
        return "", f"faces without triangles: KiCad {bare[0]:g}, ours {bare[1]:g}"
    note = f"; faces without triangles: KiCad {bare[0]:g}, ours {bare[1]:g}" if any(bare) else ""
    kicad, ours = ([pair[i] for pair in whole] for i in (0, 1))
    # A plate as thin as a letter has next to no volume, so its volume is weighed against its area too.
    volume = max(abs(a[0] - b[0]) / max(abs(a[0]), a[1] * 0.005) for a, b in zip(kicad, ours))
    area = max(abs(a[1] - b[1]) / a[1] for a, b in zip(kicad, ours))
    box = max(abs(p - q) for a, b in zip(kicad, ours) for p, q in zip(a[3:9], b[3:9]))
    gaps = max(a[2] for a in kicad), max(b[2] for b in ours)
    said = (f"by triangles: volume {volume:.3g}, area {area:.3g}, bounds {box:.3g} mm; "
            f"edges misplaced on their faces: KiCad {gaps[0]:.3g} mm, ours {gaps[1]:.3g} mm{note}")
    wrong = (volume > 0.001 or area > 0.001 or box > 2 * deflection or gaps[1] > max(gaps[0], 1e-4))
    return ("triangles differ" if wrong else ""), said


def unfilled(triangles, files):
    """How many faces of each file cannot be filled with triangles, as a viewer or slicer does.

    Volumes can agree while a face shows as a hole."""
    with ThreadPoolExecutor(2) as both:
        texts = list(both.map(lambda f: subprocess.check_output(
            [triangles, "--faces", f, "0.05", "0.02", "0.01"], text=True), files))
    return [int(text.split()[1]) for text in texts]


def check(reader, triangles, template, model, commands, work):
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
        broken = []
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
            broken.append(bad)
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
        # Some stock models are broken, and KiCad's file of them too. Ours may have no more invalid shapes than that.
        if any(broken):
            print(f"{model.name} invalid shapes: KiCad {broken[0]}, ours {broken[1]}", flush=True)
        if broken[1] > broken[0]:
            return ", ".join(errors + [f"invalid shapes: KiCad {broken[0]}, ours {broken[1]}"])
        holes = unfilled(triangles, files)
        if any(holes):
            print(f"{model.name} faces that cannot be filled: KiCad {holes[0]}, ours {holes[1]}", flush=True)
        if holes[1] > holes[0]:
            return ", ".join(errors + [f"faces that cannot be filled: KiCad {holes[0]}, ours {holes[1]}"])
        # What an integral over the surfaces calls different can be the integral's fault.
        if errors:
            why, said = by_triangles(triangles, files)
            print(model.name, "; ".join(errors), flush=True)
            print(model.name, said, flush=True)
            if not why:
                errors = []
            else:
                errors.append(f"{why} ({said})")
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
        triangles = triangle_reader_in(work)
        for model in args.models:
            why = check(reader, triangles, template, model, commands, work)
            failures += bool(why)
            print(model.name, why or "same", flush=True)
    return int(failures > 0)


if __name__ == "__main__":
    raise SystemExit(main())
