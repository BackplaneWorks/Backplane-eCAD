#!/usr/bin/env python3
"""Compare `pcb export` on multi-line stroked texts with `line_spacing` and copper graphics with negative `solder_mask_margin` against KiCad 17.4.

Usage: plot_text_mask_diff.py BLOOD_CLI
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


def make_board(body: str, mask_clear: float = 0.05) -> str:
    return f"""(kicad_pcb (version 20261031) (generator "pcbnew") (generator_version "10.99")
  (general (thickness 1.6) (legacy_teardrops no))
  (paper "A4")
  (layers
    (0 "F.Cu" signal) (2 "B.Cu" signal)
    (5 "F.SilkS" user "F.Silkscreen") (7 "B.SilkS" user "B.Silkscreen")
    (1 "F.Mask" user) (3 "B.Mask" user)
    (25 "Edge.Cuts" user)
    (35 "F.Fab" user) (33 "B.Fab" user)
  )
  (setup (pad_to_mask_clearance {mask_clear}))
  (gr_rect (start 0 0) (end 120 100) (stroke (width 0.1) (type solid)) (fill no) (layer "Edge.Cuts") (uuid "00000000-0000-4000-8000-000000000001"))
{body}
  (embedded_fonts no)
)
"""


CASES = [
    (
        "line_spacing_stroked",
        make_board(
            """
  (gr_text "Line 1\\nLine 2\\nLine 3" (at 20 20 0) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000101")
    (effects (font (size 1.2 1.2) (thickness 0.15) (line_spacing 1.5)) (justify left top)))
  (gr_text "Tight\\nRows" (at 50 20 30) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000102")
    (effects (font (size 1.0 1.5) (thickness 0.2) (bold yes) (line_spacing 0.75))))
  (gr_text "Back\\nMirror\\nBottom" (at 80 25 90) (layer "B.SilkS") (uuid "00000000-0000-4000-8000-000000000103")
    (effects (font (size 1.1 1.1) (thickness 0.12) (italic yes) (line_spacing 2.0)) (justify right bottom mirror)))
  (gr_text "Knock\\nOut" (at 30 50 0) (layer "F.Cu" knockout) (uuid "00000000-0000-4000-8000-000000000104")
    (effects (font (size 1.4 1.4) (thickness 0.2) (line_spacing 1.8))))
  (footprint "L:P" (layer "F.Cu") (at 70 60 15) (uuid "00000000-0000-4000-8000-000000000105")
    (property "Reference" "R1" (at 0 -4 0) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000106") (effects (font (size 1 1))))
    (fp_text user "FP\\nMulti\\nLine" (at 0 2 0) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000107")
      (effects (font (size 1 1) (thickness 0.15) (line_spacing 1.6)) (justify left))))
"""
        ),
    ),
    (
        "neg_mask_graphics",
        make_board(
            """
  (gr_line (start 10 10) (end 25 10) (stroke (width 0.8) (type solid)) (layers "F.Cu" "F.Mask") (solder_mask_margin -0.15) (uuid "00000000-0000-4000-8000-000000000201"))
  (gr_line (start 10 15) (end 25 15) (stroke (width 0.2) (type solid)) (layers "F.Cu" "F.Mask") (solder_mask_margin -0.2) (uuid "00000000-0000-4000-8000-000000000202"))
  (gr_line (start 10 20) (end 25 20) (stroke (width 0.6) (type dash)) (layers "F.Cu" "F.Mask") (solder_mask_margin -0.1) (uuid "00000000-0000-4000-8000-000000000203"))
  (gr_arc (start 35 10) (mid 40 15) (end 45 10) (stroke (width 0.6) (type solid)) (layers "F.Cu" "F.Mask") (solder_mask_margin -0.1) (uuid "00000000-0000-4000-8000-000000000204"))
  (gr_circle (center 20 35) (end 24 35) (stroke (width 0.2) (type solid)) (fill yes) (layers "F.Cu" "F.Mask") (solder_mask_margin -0.3) (uuid "00000000-0000-4000-8000-000000000205"))
  (gr_circle (center 35 35) (end 38 35) (stroke (width 0.6) (type solid)) (fill no) (layers "F.Cu" "F.Mask") (solder_mask_margin -0.15) (uuid "00000000-0000-4000-8000-000000000206"))
  (gr_rect (start 50 30) (end 60 38) (stroke (width 0.1) (type solid)) (fill yes) (layers "F.Cu" "F.Mask") (solder_mask_margin -0.25) (uuid "00000000-0000-4000-8000-000000000207"))
  (gr_rect (start 65 30) (end 75 38) (radius 1.0) (stroke (width 0.1) (type solid)) (fill yes) (layers "F.Cu" "F.Mask") (solder_mask_margin -0.2) (uuid "00000000-0000-4000-8000-000000000208"))
  (gr_rect (start 80 30) (end 81 31) (stroke (width 0.1) (type solid)) (fill yes) (layers "F.Cu" "F.Mask") (solder_mask_margin -0.5) (uuid "00000000-0000-4000-8000-000000000209"))
  (gr_poly (pts (xy 15 55) (xy 28 55) (xy 22 68)) (stroke (width 0.1) (type solid)) (fill yes) (layers "F.Cu" "F.Mask") (solder_mask_margin -0.3) (uuid "00000000-0000-4000-8000-000000000210"))
  (gr_curve (pts (xy 40 55) (xy 45 65) (xy 55 65) (xy 60 55)) (stroke (width 0.6) (type solid)) (layers "F.Cu" "F.Mask") (solder_mask_margin -0.1) (uuid "00000000-0000-4000-8000-000000000211"))
  (footprint "L:P" (layer "F.Cu") (at 85 60 30) (uuid "00000000-0000-4000-8000-000000000212")
    (property "Reference" "R1" (at 0 -6 0) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000213") (effects (font (size 1 1))))
    (fp_rect (start -4 -3) (end 4 3) (stroke (width 0.1) (type solid)) (fill yes) (layers "F.Cu" "F.Mask") (solder_mask_margin -0.25) (uuid "00000000-0000-4000-8000-000000000214")))
""",
            mask_clear=-0.05,
        ),
    ),
    (
        "pad_numbers_escapes",
        make_board(
            """
  (footprint "L:P" (layer "F.Cu") (at 50 50) (uuid "00000000-0000-4000-8000-000000000301")
    (property "Reference" "U1" (at 0 -10 0) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000302") (effects (font (size 1 1))))
    (pad "~{RST}" smd rect (at -12 0) (size 4 2) (layers "F.Cu") (uuid "00000000-0000-4000-8000-000000000303"))
    (pad "A_{1}" smd rect (at -6 0) (size 4 2) (layers "F.Cu") (uuid "00000000-0000-4000-8000-000000000304"))
    (pad "B^{2}" smd rect (at 0 0) (size 4 2) (layers "F.Cu") (uuid "00000000-0000-4000-8000-000000000305"))
    (pad "AB^{C_{D}}" smd rect (at 6 0) (size 4 2) (layers "F.Cu") (uuid "00000000-0000-4000-8000-000000000306"))
    (pad "AB^{C~{D}}" smd rect (at 12 0) (size 4 2) (layers "F.Cu") (uuid "00000000-0000-4000-8000-000000000307"))
    (pad "~{slash}" smd rect (at -12 5) (size 4 2) (layers "F.Cu") (uuid "00000000-0000-4000-8000-000000000308"))
    (pad "~{{slash}}" smd rect (at -6 5) (size 4 2) (layers "F.Cu") (uuid "00000000-0000-4000-8000-000000000309"))
    (pad "A{tab}BCD" smd rect (at 0 5) (size 4 2) (layers "F.Cu") (uuid "00000000-0000-4000-8000-000000000310"))
    (pad "P{colon}123" smd rect (at 6 5) (size 4 2) (layers "F.Cu") (uuid "00000000-0000-4000-8000-000000000311"))
    (pad "{x}123" smd rect (at 12 5) (size 4 2) (layers "F.Cu") (uuid "00000000-0000-4000-8000-000000000312")))
"""
        ),
    ),
    (
        "table_cell_vars",
        make_board(
            """
  (table (column_count 2) (layer "F.SilkS")
    (border (external yes) (header yes) (stroke (width 0.15) (type solid)))
    (separators (rows yes) (cols yes) (stroke (width 0.1) (type solid)))
    (column_widths 12 12) (row_heights 5 5)
    (cells
      (table_cell "R${ROW}C${COL}=${ADDR}" (start 10 10) (end 22 15) (margins 0.5 0.5 0.5 0.5) (stroke (width 0.1) (type solid)) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000401") (effects (font (size 1 1) (thickness 0.15))))
      (table_cell "${ADDR}:${LAYER}" (start 22 10) (end 34 15) (margins 0.5 0.5 0.5 0.5) (stroke (width 0.1) (type solid)) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000402") (effects (font (size 1 1) (thickness 0.15))))
      (table_cell "${ROW}-${COL}-${ADDR}" (start 10 15) (end 22 20) (margins 0.5 0.5 0.5 0.5) (stroke (width 0.1) (type solid)) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000403") (effects (font (size 1 1) (thickness 0.15))))
      (table_cell "B2=${ADDR}" (start 22 15) (end 34 20) (margins 0.5 0.5 0.5 0.5) (stroke (width 0.1) (type solid)) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000404") (effects (font (size 1 1) (thickness 0.15))))
    ))
  (footprint "L:T" (layer "F.Cu") (at 60 40) (uuid "00000000-0000-4000-8000-000000000405")
    (property "Reference" "T1" (at 0 -8 0) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000406") (effects (font (size 1 1))))
    (table (column_count 2) (layer "F.SilkS")
      (border (external yes) (header no) (stroke (width 0.15) (type solid)))
      (separators (rows yes) (cols yes) (stroke (width 0.1) (type solid)))
      (column_widths 10 10) (row_heights 5)
      (cells
        (table_cell "${REFERENCE}:${ADDR}" (start -10 -2.5) (end 0 2.5) (margins 0.5 0.5 0.5 0.5) (stroke (width 0.1) (type solid)) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000407") (effects (font (size 1 1) (thickness 0.15))))
        (table_cell "${ROW}/${COL}" (start 0 -2.5) (end 10 2.5) (margins 0.5 0.5 0.5 0.5) (stroke (width 0.1) (type solid)) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000408") (effects (font (size 1 1) (thickness 0.15))))
      )))
"""
        ),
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


def run_export(exe: str, fmt: str, board: Path, out: Path, extra: list[str] | None = None) -> tuple[int, dict[str, bytes], str]:
    env = {**os.environ, "BLOOD_KICAD_NO_BRIDGE": "1"}
    layers = "F.Cu,B.Cu,F.Mask,B.Mask,F.SilkS,B.SilkS,F.Fab,B.Fab,Edge.Cuts"
    ex = list(extra or [])
    if fmt == "gerbers":
        out.mkdir()
        cmd = [exe, "pcb", "export", "gerbers", "-l", layers, *ex, "-o", str(out), str(board)]
    elif fmt == "svg":
        cmd = [exe, "pcb", "export", "svg", "-l", layers, "--mode-single", *ex, "-o", str(out), str(board)]
    elif fmt == "dxf":
        out.mkdir()
        cmd = [exe, "pcb", "export", "dxf", "-l", layers, "--mode-multi", *ex, "-o", str(out), str(board)]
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
    tmp = Path(tempfile.mkdtemp(prefix="plot-text-mask-", dir=os.environ.get("BP_TMP")))
    bad = 0
    total = 0
    try:
        for name, text in CASES:
            board = tmp / f"{name}.kicad_pcb"
            board.write_text(text)
            for fmt in ("gerbers", "svg", "dxf"):
                total += 1
                ext = "" if fmt in ("gerbers", "dxf") else ".svg"
                ko = tmp / f"k_{name}_{fmt}{ext}"
                bo = tmp / f"b_{name}_{fmt}{ext}"
                ex = ["--sp", "--spn"] if name == "pad_numbers_escapes" else []
                krc, kf, _ = run_export(KICAD, fmt, board, ko, ex)
                brc, bf, berr = run_export(cli, fmt, board, bo, ex)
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

        # Regression check: (scale 0.0000000005 0) must still be refused.
        total += 1
        zero_y = make_board('  (footprint "L:P" (layer "F.Cu") (transform (translate 50 50) (rotate 0) (scale 0.0000000005 0)) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu")))')
        p = tmp / "zero_y.kicad_pcb"
        p.write_text(zero_y)
        brc, _, berr = run_export(cli, "svg", p, tmp / "zero_y.svg")
        if brc != 2:
            bad += 1
            print(f"FAIL zero_y: expected rc=2, got {brc} ({berr!r})")
        else:
            print("REFUSED zero_y (rc=2 as expected)")
    finally:
        shutil.rmtree(tmp)
    print(f"{total - bad} of {total} passed")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
