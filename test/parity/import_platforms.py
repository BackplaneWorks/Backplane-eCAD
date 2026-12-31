"""Run native import regressions with a Backplane-eCAD CLI and a KiCad 11 qa/data tree."""

import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile


def check(cli, data):
    with tempfile.TemporaryDirectory(prefix="import checks ", dir=os.getenv("BP_TMP")) as temp:
        root = Path(temp).resolve()

        def run(*args):
            result = subprocess.run(
                [cli, *args], cwd=root, capture_output=True, timeout=300,
                env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1"),
            )
            if result.returncode:
                raise RuntimeError((args, result.returncode, result.stdout[-800:], result.stderr[-800:]))

        def load(source, project=False):
            source = data / source
            target = root / source.stem
            target.mkdir()
            # Keep any rules and companion files created during import in the scratch folder.
            local = shutil.copy2(source, target)
            output = target / ("test.kicad_pro" if project else "test.kicad_pcb")
            run(*(["import"] if project else ["pcb", "import"]), local, "-o", output)
            return output

        board = load("pcbnew/issue25474/260806.asc")
        assert len(re.findall(r"\(connect_pads yes\s+\(clearance 0\)", board.read_text("utf-8"))) == 9
        report = root / "drc.json"
        run("pcb", "drc", "--refill-zones", "--format", "json", "-o", report, board)
        assert json.loads(report.read_text("utf-8"))["unconnected_items"] == []
        clay = load("pcbnew/plugins/pads/ClaySight_MK1/ClaySight_MK1.asc")
        assert '(footprint "RASPBERRY_PI_PICO__RASPBERRY_PI_PICO_W"' in clay.read_text("utf-8")
        print("PADS solid connections, clearance, refill and footprint ID passed", flush=True)

        boards = "pcbnew/plugins/allegro/boards/"
        for source, ref, expected, count in (
            ("OpenBreath_encoder_v174/motor_encoder_brd.brd", "BR1", "(solder_paste_margin -0.0635)", 2),
            ("BeagleBone-AI/BeagleBone-AI.brd", "ID3", "(solder_mask_margin 1.016)", 1),
            ("CutiePi_V2_3_v166/CutiePi_V2_3.brd", "J13", '(layers "F.Mask")', 19),
        ):
            text = load(boards + source).read_text("utf-8")
            parts = [p for p in text.split('\n\t(footprint ')[1:] if f'(property "Reference" "{ref}"' in p]
            assert len(parts) == 1 and parts[0].count(expected) == count, ref
        print("Allegro BR1, ID3 and J13 apertures passed", flush=True)

        project = load("eeschema/plugins/orcad/issue25502/RR_MR3610_TRANSMITTER.DSN", project=True)
        meta = json.loads(project.read_text("utf-8"))
        roots = meta["schematic"]["top_level_sheets"]
        assert [r["name"] for r in roots] == ["g_Block Diagram", "FRONT PAGE", "Top_Sheet"]
        files = {f.name: f.read_text("utf-8") for f in project.parent.glob("*.kicad_sch")}
        assert len(files) == len(meta["sheets"]) == 22
        for item in roots:
            assert item["uuid"] in files[item["filename"]]
        children = set()
        total = 0
        for text in files.values():
            for sheet in text.split("\n\t(sheet\n")[1:]:
                body = sheet.split("\n\t)", 1)[0]
                child = re.search(r'\(property "Sheetfile" "([^"]+)"', body)[1]
                children.add(child)
                pins = body.count("\n\t\t(pin ")
                assert pins == files[child].count("\n\t(hierarchical_label "), child
                total += pins
        assert len(children) == 19 and total == 324
        assert set(files) - children == {r["filename"] for r in roots}
        print("OrCAD 22 sheets, 3 roots, 19 links and 324 pins passed", flush=True)


if __name__ == "__main__":
    print(platform.system(), platform.machine(), flush=True)
    check(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve())
