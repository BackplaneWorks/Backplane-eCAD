#!/usr/bin/env python3
"""Compare `pcb export` (gerbers, svg, pdf, ps, dxf, stats, copper-json) on uniformly scaled footprints against KiCad 17.4.

Usage: scaled_plot_diff.py BLOOD_CLI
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


def make_board(fp_body: str, scale: str = "2 2", rot: float = 0, layer: str = "F.Cu") -> str:
    return f"""(kicad_pcb (version 20261031) (generator "pcbnew") (generator_version "10.99")
  (general (thickness 1.6) (legacy_teardrops no))
  (paper "A4")
  (layers
    (0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal)
    (9 "F.Paste" user) (11 "B.Paste" user)
    (5 "F.SilkS" user "F.Silkscreen") (7 "B.SilkS" user "B.Silkscreen")
    (1 "F.Mask" user) (3 "B.Mask" user)
    (25 "Edge.Cuts" user)
    (35 "F.Fab" user) (33 "B.Fab" user)
  )
  (setup (pad_to_mask_clearance 0.1) (pad_to_paste_clearance -0.02))
  (gr_rect (start 0 0) (end 120 100) (stroke (width 0.1) (type solid)) (fill no) (layer "Edge.Cuts") (uuid "00000000-0000-4000-8000-000000000001"))
  (footprint "L:P" (layer "{layer}") (uuid "00000000-0000-4000-8000-000000000002")
    (transform (translate 60 50) (rotate {rot}) (scale {scale}))
    (property "Reference" "R1" (at 0 -6 0) (layer "{"B.SilkS" if layer == "B.Cu" else "F.SilkS"}") (uuid "00000000-0000-4000-8000-000000000003") (effects (font (size 1 1))))
    (property "Value" "10k" (at 0 6 0) (layer "{"B.Fab" if layer == "B.Cu" else "F.Fab"}") (uuid "00000000-0000-4000-8000-000000000004") (effects (font (size 1.2 1.2) (thickness 0.15) (bold yes))))
{fp_body}
    (embedded_fonts no)
  )
  (embedded_fonts no)
)
"""


CASES = [
    (
        "pads_paste_drill_scale2",
        make_board(
            """
    (pad "1" smd rect (at -4 0) (size 1 2) (layers "F.Cu" "F.Mask" "F.Paste") (solder_mask_margin 0.05) (solder_paste_margin 0.05) (solder_paste_margin_ratio -0.1) (uuid "00000000-0000-4000-8000-000000000101"))
    (pad "2" thru_hole circle (at 4 0 30) (size 1.5 1.5) (drill oval 0.6 0.8 (offset 0.1 0.2)) (layers "*.Cu" "*.Mask") (uuid "00000000-0000-4000-8000-000000000102"))
    (pad "3" smd roundrect (at 0 -3) (size 1.6 1.2) (roundrect_rratio 0.25) (chamfer_ratio 0.2) (chamfer top_left) (layers "F.Cu" "F.Paste") (uuid "00000000-0000-4000-8000-000000000103"))
    (pad "4" smd trapezoid (at 0 3) (size 1.5 1.0) (rect_delta 0 0.2) (layers "F.Cu") (uuid "00000000-0000-4000-8000-000000000104"))
    (pad "5" thru_hole oval (at -4 3 45) (size 1.8 1.0) (drill 0.5) (layers "*.Cu") (remove_unused_layers no) (uuid "00000000-0000-4000-8000-000000000105")
      (padstack (mode front_inner_back) (layer "Inner" (shape circle) (size 1.2 1.2)) (layer "B.Cu" (shape rect) (size 1.6 1.4)))
    )
""",
            scale="2 2",
            rot=0,
        ),
    ),
    (
        "roundrect_rot30_scale15",
        make_board(
            """
    (pad "1" smd roundrect (at -2 1 30) (size 1.6 1.0) (roundrect_rratio 0.25) (layers "F.Cu" "F.Mask" "F.Paste") (solder_paste_margin 0.02) (solder_paste_margin_ratio -0.05) (uuid "00000000-0000-4000-8000-000000000201"))
    (fp_rect (start -2 -1) (end 2 1) (radius 0.3) (stroke (width 0.12) (type solid)) (fill no) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000202"))
    (fp_line (start -3 0) (end 3 0) (stroke (width 0.15) (type dash)) (layer "F.Fab") (uuid "00000000-0000-4000-8000-000000000203"))
""",
            scale="1.5 1.5",
            rot=30,
        ),
    ),
    (
        "graphics_scale2_rot0",
        make_board(
            """
    (fp_line (start -3 -2) (end 3 -2) (stroke (width 0) (type solid)) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000301"))
    (fp_line (start -3 -1) (end 3 -1) (stroke (width 0.2) (type dash)) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000302"))
    (fp_line (start -3 -4) (end 3 -4) (stroke (width 0) (type dash)) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000309"))
    (fp_line (start -3 -5) (end 3 -5) (stroke (width 0.2) (type dash)) (layer "F.Cu") (uuid "00000000-0000-4000-8000-000000000310"))
    (fp_line (start -3 -5) (end 3 -5) (stroke (width 0.2) (type dash)) (layer "F.Mask") (uuid "00000000-0000-4000-8000-000000000311"))
    (fp_rect (start -2 0) (end 2 2) (radius 0.4) (stroke (width 0.15) (type solid)) (fill no) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000303"))
    (fp_circle (center -4 0) (end -3 0) (stroke (width 0.15) (type solid)) (fill yes) (layer "F.Fab") (uuid "00000000-0000-4000-8000-000000000304"))
    (fp_arc (start 3 0) (mid 4 1) (end 5 0) (stroke (width 0.12) (type solid)) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000305"))
    (fp_poly (pts (xy -1 3) (xy 1 3) (xy 0 4.5)) (stroke (width 0.1) (type solid)) (fill yes) (layer "F.Cu") (uuid "00000000-0000-4000-8000-000000000306"))
    (fp_curve (pts (xy -2 3) (xy -1 4) (xy 1 4) (xy 2 3)) (stroke (width 0.12) (type solid)) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000307"))
    (fp_ellipse (center 0 -3) (major_radius 1.5) (minor_radius 0.8) (rotation_angle 20) (stroke (width 0.1) (type solid)) (fill no) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000308"))
""",
            scale="2 2",
            rot=0,
        ),
    ),
    (
        "back_half_rot90",
        make_board(
            """
    (fp_rect (start -2 -2) (end 2 2) (radius 0.5) (stroke (width 0.2) (type solid)) (fill no) (layer "B.SilkS") (uuid "00000000-0000-4000-8000-000000000401"))
    (pad "1" smd rect (at -2 0 90) (size 2 1) (layers "B.Cu" "B.Mask" "B.Paste") (uuid "00000000-0000-4000-8000-000000000402"))
    (fp_text user "TEST" (at 0 3 90) (layer "B.SilkS") (uuid "00000000-0000-4000-8000-000000000403") (effects (font (size 1 1) (thickness 0.2)) (justify mirror)))
""",
            scale="0.5 0.5",
            rot=90,
            layer="B.Cu",
        ),
    ),
    (
        "scaled_textbox_and_collinear_arc",
        make_board(
            """
    (fp_text_box "Hello world" (start -6 -3) (end 6 3) (stroke (width 0.100001) (type solid)) (border yes) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000451")
      (effects (font (size 1 1) (thickness 0.15))))
    (fp_text_box "Explicit margins" (start -6 4) (end 6 9) (margins 0.4 0.3 0.4 0.3) (stroke (width 0.15) (type dash)) (border yes) (layer "F.Fab") (uuid "00000000-0000-4000-8000-000000000452")
      (effects (font (size 1 1) (thickness 0.15)) (justify left top)))
    (fp_arc (start -5 -5) (mid 0 -5) (end 5 -5) (stroke (width 0.15) (type dash)) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000453"))
""",
            scale="2 2",
            rot=0,
        ),
    ),
]

REFUSED = [
    ("anisotropic", make_board('    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (uuid "00000000-0000-4000-8000-000000000501"))', scale="2 1.5")),
    ("negative", make_board('    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (uuid "00000000-0000-4000-8000-000000000502"))', scale="-2 -2")),
    ("table_in_scaled", make_board('    (table (column_count 1) (border (external yes) (header no) (stroke (width 0.1) (type solid))) (separators (rows no) (cols no) (stroke (width 0.1) (type solid))) (column_widths 5) (row_heights 3) (cells (table_cell "a" (start 0 0) (end 5 3) (margins 0.2 0.2 0.2 0.2) (stroke (width 0.1) (type solid)) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000503") (effects (font (size 1 1))))))', scale="2 2")),
    ("custom_pad_in_scaled", make_board('    (pad "1" smd custom (at 0 0) (size 0.5 0.5) (layers "F.Cu") (options (clearance outline) (anchor circle)) (primitives (gr_line (start 0 0) (end 1 0) (width 0.2))) (uuid "00000000-0000-4000-8000-000000000504"))', scale="2 2")),
]


def norm_gerber(b: bytes) -> bytes:
    out = []
    for line in b.splitlines():
        if line.startswith((b"G04 Created by", b"%TF.CreationDate", b"%TF.GenerationSoftware")):
            continue
        out.append(line)
    return b"\n".join(out)


def norm_svg(b: bytes) -> bytes:
    s = b.decode("utf-8", errors="replace")
    s = re.sub(r"<desc>.*?</desc>", "<desc/>", s, flags=re.S)
    s = re.sub(r"<title>.*?</title>", "<title/>", s, flags=re.S)
    return s.encode()


def norm_stats(b: bytes) -> bytes:
    return b"\n".join(l for l in b.splitlines() if not l.startswith((b"Date:", b"- Date:")))


def run_export(exe: str, fmt: str, board: Path, out: Path) -> tuple[int, dict[str, bytes], str]:
    env = {**os.environ, "BLOOD_KICAD_NO_BRIDGE": "1"}
    if fmt == "gerbers":
        out.mkdir()
        cmd = [exe, "pcb", "export", "gerbers", "-l", "F.Cu,In1.Cu,B.Cu,F.Mask,B.Mask,F.Paste,B.Paste,F.SilkS,B.SilkS,F.Fab,B.Fab,Edge.Cuts", "-o", str(out), str(board)]
    elif fmt == "svg":
        cmd = [exe, "pcb", "export", "svg", "-l", "F.Cu,B.Cu,F.SilkS,B.SilkS,F.Fab,B.Fab,Edge.Cuts", "--mode-single", "-o", str(out), str(board)]
    elif fmt == "dxf":
        out.mkdir()
        cmd = [exe, "pcb", "export", "dxf", "-l", "F.Cu,F.SilkS,B.SilkS,Edge.Cuts", "--mode-multi", "-o", str(out), str(board)]
    elif fmt == "stats":
        cmd = [exe, "pcb", "export", "stats", "-o", str(out), str(board)]
    elif fmt == "copper-json":
        cmd = [exe, "pcb", "export", "copper-json", "-o", str(out), str(board)]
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
        if fmt == "svg":
            raw = norm_svg(raw)
        elif fmt == "stats":
            raw = norm_stats(raw)
        files["out"] = raw
    return r.returncode, files, r.stderr.strip()


def main() -> int:
    cli = os.path.abspath(sys.argv[1])
    tmp = Path(tempfile.mkdtemp(prefix="scaled-plot-", dir=os.environ.get("BP_TMP")))
    bad = 0
    total = 0
    try:
        for name, text in CASES:
            board = tmp / f"{name}.kicad_pcb"
            board.write_text(text)
            for fmt in ("gerbers", "svg", "dxf", "stats", "copper-json"):
                total += 1
                ext = "" if fmt in ("gerbers", "dxf") else (".svg" if fmt == "svg" else (".txt" if fmt == "stats" else ".json"))
                ko = tmp / f"k_{name}_{fmt}{ext}"
                bo = tmp / f"b_{name}_{fmt}{ext}"
                krc, kf, kerr = run_export(KICAD, fmt, board, ko)
                brc, bf, berr = run_export(cli, fmt, board, bo)
                if krc != brc or set(kf.keys()) != set(bf.keys()):
                    bad += 1
                    print(f"FAIL {name} {fmt}: rc {krc} vs {brc}, files {sorted(kf)} vs {sorted(bf)}, err={berr!r}")
                    continue
                diffs = [k for k in sorted(kf) if kf[k] != bf[k]]
                if diffs:
                    bad += 1
                    print(f"DIFF {name} {fmt}: {diffs}")
                    for k in diffs[:1]:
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

        for name, text in REFUSED:
            total += 1
            board = tmp / f"{name}.kicad_pcb"
            board.write_text(text)
            brc, _, berr = run_export(cli, "svg", board, tmp / f"b_{name}.svg")
            if brc != 2:
                bad += 1
                print(f"FAIL refused {name}: expected rc=2, got {brc} ({berr!r})")
            else:
                print(f"REFUSED {name} (rc=2 as expected)")
    finally:
        shutil.rmtree(tmp)
    print(f"{total - bad} of {total} passed")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
