#!/usr/bin/env python3
"""Compare `pcb export` (`gerbers`, `svg`, `dxf`) on boards with `.kicad_dru` custom mask and paste margin rules against KiCad 17.4.

Usage: dru_margin_plot_diff.py BLOOD_CLI
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

KICAD = os.environ.get(
    "KICAD_CLI",
    str(Path.home() / ".backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli"),
)

BOARD = """(kicad_pcb (version 20261031) (generator "pcbnew") (generator_version "10.99")
  (general (thickness 1.6) (legacy_teardrops no))
  (paper "A4")
  (layers
    (0 "F.Cu" signal) (2 "B.Cu" signal)
    (9 "F.Paste" user) (11 "B.Paste" user)
    (5 "F.SilkS" user "F.Silkscreen") (7 "B.SilkS" user "B.Silkscreen")
    (1 "F.Mask" user) (3 "B.Mask" user)
    (25 "Edge.Cuts" user)
  )
  (setup (pad_to_mask_clearance 0.05) (pad_to_paste_clearance 0) (pad_to_paste_clearance_ratio 0))
  (net 0 "")
  (net 1 "SIG")
  (gr_rect (start 0 0) (end 100 80) (stroke (width 0.1) (type solid)) (fill no) (layer "Edge.Cuts") (uuid "00000000-0000-4000-8000-000000000001"))
  (footprint "L:P" (layer "F.Cu") (at 30 30) (uuid "00000000-0000-4000-8000-000000000002")
    (property "Reference" "U1" (at 0 -8 0) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000003") (effects (font (size 1 1))))
    (pad "1" smd rect (at -6 0) (size 2 1) (layers "F.Cu" "F.Mask" "F.Paste") (net 1 "SIG") (uuid "00000000-0000-4000-8000-000000000101"))
    (pad "2" smd rect (at 0 0) (size 2 1) (layers "F.Cu" "F.Mask" "F.Paste") (solder_mask_margin 0.25) (solder_paste_margin -0.05) (uuid "00000000-0000-4000-8000-000000000102"))
    (pad "3" thru_hole circle (at 6 0) (size 1.8 1.8) (drill 0.8) (layers "*.Cu" "*.Mask") (net 1 "SIG") (uuid "00000000-0000-4000-8000-000000000103"))
  )
  (footprint "L:P2" (layer "F.Cu") (at 65 30) (solder_mask_margin 0.12) (uuid "00000000-0000-4000-8000-000000000004")
    (property "Reference" "U2" (at 0 -8 0) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000005") (effects (font (size 1 1))))
    (pad "1" smd rect (at 0 0) (size 2 1) (layers "F.Cu" "F.Mask" "F.Paste") (uuid "00000000-0000-4000-8000-000000000104"))
    (pad "9" smd rect (at 10 0) (size 10 10) (layers "F.Cu" "F.Mask" "F.Paste") (solder_paste_margin_ratio -0.0124) (uuid "00000000-0000-4000-8000-000000000105"))
  )
  (segment (start 20 50) (end 40 50) (width 0.5) (layer "F.Cu") (net 1) (uuid "00000000-0000-4000-8000-000000000201"))
  (via (at 50 50) (size 1.0) (drill 0.5) (layers "F.Cu" "B.Cu") (net 1) (uuid "00000000-0000-4000-8000-000000000202"))
  (gr_rect (start 60 45) (end 70 55) (stroke (width 0.2) (type solid)) (fill yes) (layers "F.Cu" "F.Mask") (uuid "00000000-0000-4000-8000-000000000203"))
  (embedded_fonts no)
)
"""

CASES = [
    (
        "mask_and_paste_rules",
        """(version 1)
(rule pad1_mask
  (condition "A.Pad_Number == '1'")
  (constraint solder_mask_expansion (opt 0.18mm)))
(rule back_mask
  (layer "B.Mask")
  (constraint solder_mask_expansion (opt 0.30mm)))
(rule pad1_paste_abs
  (condition "A.Pad_Number == '1'")
  (constraint solder_paste_abs_margin (opt -0.08mm)))
(rule pad1_paste_rel
  (condition "A.Pad_Number == '1'")
  (constraint solder_paste_rel_margin (opt -10%)))
(rule via_mask
  (condition "A.Type == 'Via'")
  (constraint solder_mask_expansion (opt 0.22mm)))
(rule graphic_mask
  (condition "A.Type == 'Graphic'")
  (constraint solder_mask_expansion (opt -0.15mm)))
""",
    ),
    (
        "fp_condition_rule",
        """(version 1)
(rule fp_mask
  (condition "A.Type == 'Footprint' && A.Reference == 'U1'")
  (constraint solder_mask_expansion (opt 0.14mm)))
(rule fp_paste
  (condition "A.Type == 'Footprint' && A.Reference == 'U2'")
  (constraint solder_paste_abs_margin (opt 0.04mm))
  (constraint solder_paste_rel_margin (opt -5%)))
""",
    ),
    (
        "abs_only_no_rel_quant",
        """(version 1)
(rule pad1_paste_abs
  (condition "A.Pad_Number == '1'")
  (constraint solder_paste_abs_margin (opt -0.04mm)))
""",
    ),
]


def norm_gerber(b: bytes) -> bytes:
    return b"\n".join(
        l for l in b.splitlines()
        if not l.startswith((b"G04 Created by", b"%TF.CreationDate", b"%TF.GenerationSoftware"))
    )


def norm_svg(b: bytes) -> bytes:
    s = b.decode("utf-8", errors="replace")
    s = re.sub(r"<desc>.*?</desc>", "<desc/>", s, flags=re.S)
    s = re.sub(r"<title>.*?</title>", "<title/>", s, flags=re.S)
    return s.encode()


def run_export(exe: str, fmt: str, board: Path, out: Path) -> tuple[int, dict[str, bytes], str]:
    env = {**os.environ, "BLOOD_KICAD_NO_BRIDGE": "1"}
    layers = "F.Cu,B.Cu,F.Mask,B.Mask,F.Paste,B.Paste,Edge.Cuts"
    if fmt == "gerbers":
        out.mkdir()
        cmd = [exe, "pcb", "export", "gerbers", "-l", layers, "-o", str(out), str(board)]
    elif fmt == "svg":
        cmd = [exe, "pcb", "export", "svg", "-l", layers, "--mode-single", "-o", str(out), str(board)]
    elif fmt == "dxf":
        out.mkdir()
        cmd = [exe, "pcb", "export", "dxf", "-l", layers, "--mode-multi", "-o", str(out), str(board)]
    else:
        raise ValueError(fmt)
    r = subprocess.run(cmd, capture_output=True, text=True, env=env, timeout=120)
    files = {}
    if out.is_dir():
        for f in sorted(out.iterdir()):
            if f.is_file() and f.suffix != ".gbrjob":
                raw = f.read_bytes()
                files[f.name] = norm_gerber(raw) if fmt == "gerbers" else raw
    elif out.is_file():
        raw = out.read_bytes()
        files["out"] = norm_svg(raw) if fmt == "svg" else raw
    return r.returncode, files, r.stderr.strip()


def main() -> int:
    cli = os.path.abspath(sys.argv[1])
    tmp = Path(tempfile.mkdtemp(prefix="dru-margins-", dir=os.environ.get("BP_TMP")))
    bad = 0
    total = 0
    try:
        for name, dru in CASES:
            board = tmp / f"{name}.kicad_pcb"
            board.write_text(BOARD)
            (tmp / f"{name}.kicad_dru").write_text(dru)
            for fmt in ("gerbers", "svg", "dxf"):
                total += 1
                ext = "" if fmt in ("gerbers", "dxf") else ".svg"
                ko = tmp / f"k_{name}_{fmt}{ext}"
                bo = tmp / f"b_{name}_{fmt}{ext}"
                krc, kf, _ = run_export(KICAD, fmt, board, ko)
                brc, bf, berr = run_export(cli, fmt, board, bo)
                if krc != brc or set(kf.keys()) != set(bf.keys()):
                    bad += 1
                    print(f"FAIL {name} {fmt}: rc {krc} vs {brc}, err={berr!r}")
                    continue
                diffs = [k for k in sorted(kf) if kf[k] != bf[k]]
                if diffs:
                    bad += 1
                    print(f"DIFF {name} {fmt}: {diffs}")
                    for k in diffs[:2]:
                        kl = kf[k].splitlines()
                        bl = bf[k].splitlines()
                        for ln, (a, b) in enumerate(zip(kl, bl), 1):
                            if a != b:
                                print(f"  {k}:{ln}\n    KiCad: {a[:140]!r}\n    Blood: {b[:140]!r}")
                                break
                        else:
                            print(f"  {k}: len {len(kl)} vs {len(bl)}")
                else:
                    print(f"SAME {name} {fmt} ({len(kf)} files)")
    finally:
        shutil.rmtree(tmp)
    print(f"{total - bad} of {total} passed")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
