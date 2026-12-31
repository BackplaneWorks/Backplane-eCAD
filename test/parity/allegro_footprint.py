"""Check KiCad 11's test_allegro_footprints.cpp examples with CLI and qa/data."""

import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


def check(cli, qa):
    source = qa / "pcbnew/plugins/allegro/footprints"
    with tempfile.TemporaryDirectory(prefix="dra checks ") as scratch:
        def convert(name):
            drawing = source / (name + ".dra")
            out = Path(scratch) / (name + ".pretty")
            before = drawing.read_bytes()
            subprocess.run([cli, "fp", "upgrade", "-o", out, drawing], check=True,
                           env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1"))
            assert drawing.read_bytes() == before
            text = (out / (name + ".kicad_mod")).read_text(encoding="utf-8")
            assert f'(footprint "{name}"' in text
            flat = " ".join(text.split())
            assert '(property "Reference" "REF**"' in flat
            pads = flat.split("(pad ")[1:]
            print(name, len(pads), "pads,", flat.count("(zone "), "zones")
            drawings = re.split(r'\(fp_(?:line|arc|circle|rect|poly|curve) ', flat)[1:]
            layers = {re.search(r'\(layer "([^"]+)"', d)[1] for d in drawings}
            assert "Edge.Cuts" not in layers
            if oracle := os.getenv("KICAD_ORACLE_CLI"):
                subprocess.run([oracle, "fp", "upgrade", "--force", out], check=True)
                saved = (out / (name + ".kicad_mod")).read_text(encoding="utf-8")
                assert saved.count("(pad ") == len(pads)
                assert saved.count("(zone") == text.count("(zone")
            return flat, pads, layers

        text, pads, layers = convert("0805")
        assert len(pads) == 2 and {p.split()[0] for p in pads} == {'"1"', '"2"'}
        for pad in pads:
            assert re.search(r'smd \w+ \(at -?0\.95 0 90\) \(size 1\.5 1\.3\)', pad)
            assert '(layers "F.Cu"' in pad
        assert '(attr smd)' in text
        assert '(hide yes)' not in text.split('(property "Reference"', 1)[1].split('(property ', 1)[0]
        assert {"F.SilkS", "F.CrtYd"} <= layers
        assert not re.search(r'\(fp_text user "[12]"', text)
        text, pads, _ = convert("pth1100c40u_m4")
        assert '(attr through_hole)' in text and pads
        assert ' thru_hole ' in pads[0] and '(drill ' in pads[0]
        text, pads, layers = convert("con_sdcard_13f_sm_ra_511")
        assert len(pads) == 15
        assert {p.split()[0].strip('"') for p in pads} == {"", "3A", *map(str, range(1, 13))}
        assert sum(' smd ' in p for p in pads) == 13
        assert sum(' np_thru_hole ' in p and '(drill ' in p for p in pads) == 2
        assert {"F.SilkS", "F.Fab", "F.CrtYd"} <= layers and not {"F.Cu", "B.Cu"} & layers
        zones = text.split("(zone ")[1:]
        assert len(zones) == 10 and all("(keepout " in z for z in zones)
        assert sum('(layer "B.Cu")' in z for z in zones) == 2
        assert sum('(layers "*.Cu")' in z or '(layers "F.Cu" "B.Cu" "In1.Cu"' in z for z in zones) == 4
        assert sum('User' in z for z in zones) == 4
        print("All three Allegro package drawings passed")


if __name__ == "__main__":
    check(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve())
