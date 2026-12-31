#!/usr/bin/env python3
"""pcb import of TARGET 3001! (.t3001) boards against KiCad:
   python3 test/parity/target3001_pcb_import.py BLOOD_CLI KICAD_CLI
"""
import tempfile
import os, shutil, struct, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
T = f"{(os.environ.get('BP_TMP') or tempfile.gettempdir())}/t3001-pcb-{os.getpid()}/"
os.makedirs(T, exist_ok=True)

def lstr(s: str) -> bytes:
    b = s.encode('cp1252')
    return struct.pack('<I', len(b)) + b

def base(tag, comp=0, sig=0, x=0, y=0, flags=0, status=0, layer=0, props=()):
    out = bytearray()
    out.append(tag)
    out += struct.pack('<HHiiBBBB', comp, sig, x, y, flags, status, layer, tag)
    if (flags & 0xfe) == 2:
        out += struct.pack('<I', 0)
    out += struct.pack('<I', len(props) * 2)
    for k, v in props:
        out += lstr(k) + lstr(v)
    return bytes(out)

def elem_list(items):
    out = bytearray([16])
    out += struct.pack('<I', len(items))
    for it in items:
        out += it
    return bytes(out)

def make_line(x1, y1, x2, y2, width, layer, sig=0, comp=0, clr=0, dash=0, round_ends=1):
    return base(1, comp=comp, sig=sig, x=x1, y=y1, layer=layer) + struct.pack('<iiiiBB', x2, y2, width, clr, dash, round_ends)

def make_pad(x, y, w, h, drill, shape, layer, number=1, sig=0, comp=0, direction=0.0, clr=0, props=()):
    return base(3, comp=comp, sig=sig, x=x, y=y, layer=layer, props=props) + struct.pack('<fBiiiiiH', direction, shape, w, h, clr, drill, 0, number)

def make_tri(x1, y1, x2, y2, x3, y3, layer, sig=0, comp=0):
    return base(4, comp=comp, sig=sig, x=x1, y=y1, layer=layer) + struct.pack('<iiii', x2, y2, x3, y3)

def make_rect(x, y, w, h, layer, direction=0.0, sig=0, comp=0):
    return base(5, comp=comp, sig=sig, x=x, y=y, layer=layer) + struct.pack('<iif', h, w, direction)

def make_arc(sx, sy, ex, ey, cx, cy, r, width, sa, ea, layer, sig=0, comp=0, clr=0):
    return base(6, comp=comp, sig=sig, x=sx, y=sy, layer=layer) + struct.pack('<iiiiiiiff', ex, ey, cx, cy, r, width, clr, sa, ea)

def make_disc(x, y, r, layer, sig=0, comp=0):
    return base(7, comp=comp, sig=sig, x=x, y=y, layer=layer) + struct.pack('<i', r)

def make_text(x, y, txt, h, w, layer, direction=0.0, weight=10, mirrored=0, func=0, font="TARGET", comp=0, flags=0):
    return base(8, comp=comp, x=x, y=y, flags=flags, layer=layer) + lstr(txt) + struct.pack('<iifBBBB', h, w, direction, weight, 0, mirrored, func) + lstr(font)

def make_fiducial(x, y, kind, r, width, layer, direction=0.0, comp=0):
    return base(9, comp=comp, x=x, y=y, layer=layer) + struct.pack('<Biif', kind, r, width, direction)

def make_spline(x1, y1, ex, ey, cx, cy, width, layer, sig=0, comp=0, clr=0):
    return base(14, comp=comp, sig=sig, x=x1, y=y1, layer=layer) + struct.pack('<iiiiii', ex, ey, cx, cy, width, clr)

def make_package(x, y, pkg_name, layer=21, bottom=0, direction=0.0, comp=0):
    return base(12, comp=comp, x=x, y=y, layer=layer) + lstr(pkg_name) + lstr("") + struct.pack('<HBf', 0, bottom, direction)

def make_component(comp_id, prefix, num, value, pkg_items):
    return (base(10, comp=comp_id)
            + lstr(f"{prefix}{num}") + lstr(value) + lstr(prefix) + lstr("") + lstr("") + lstr("")
            + struct.pack('<HHB', num, 0, 0)
            + elem_list(pkg_items)
            + bytes([255])  # no symbols
            + bytes(5))

def make_signal(sig_id, name, tracks=(), props=()):
    return (base(13, sig=sig_id, props=props)
            + lstr(name)
            + bytes([255])  # no schematic conns
            + elem_list(tracks)
            + struct.pack('<ii', 0, 0)
            + lstr("") + lstr("") + bytes(48) + lstr(""))

def build_t3001(signals=(), components=(), board_items=(), layer_funcs=None, layer_assocs=None):
    # Default TARGET 3001! layer functions:
    # 2=COPPER_BOTTOM(0), 16=COPPER_TOP(2), 18=MASK_TOP(12), 19=PASTE_TOP(15),
    # 20=MASK_BOTTOM(11), 21=POSITION_TOP(4), 7=POSITION_BOTTOM(3), 23=OUTLINE(21),
    # 24=DIMENSIONING(20), 0=AREA_BOTTOM(8), 14=AREA_TOP(10), 15=DELETION_TOP(7)
    lf = bytearray([24] * 100)
    la = bytearray([255] * 100)
    lf[0] = 8; la[0] = 2     # AREA_BOTTOM -> Cu bottom
    lf[1] = 5; la[1] = 2     # DELETION_BOTTOM -> Cu bottom
    lf[2] = 0                # COPPER_BOTTOM
    lf[7] = 3                # POSITION_BOTTOM
    lf[14] = 10; la[14] = 16 # AREA_TOP -> Cu top
    lf[15] = 7; la[15] = 16  # DELETION_TOP -> Cu top
    lf[16] = 2               # COPPER_TOP
    lf[18] = 12              # MASK_TOP
    lf[19] = 15              # PASTE_TOP
    lf[20] = 11              # MASK_BOTTOM
    lf[21] = 4               # POSITION_TOP
    lf[23] = 21              # OUTLINE
    lf[24] = 20              # DIMENSIONING
    if layer_funcs:
        for k, v in layer_funcs.items(): lf[k] = v
    if layer_assocs:
        for k, v in layer_assocs.items(): la[k] = v

    out = bytearray()
    out += struct.pack('<i', 0x2320)  # version before SETTINGS_A (simple settings block)
    out += lstr("TARGET") + lstr("TARGET") + lstr("TARGET")
    out += bytes(70 + 94) + lf + la + bytes(119) + bytes([0])
    out += elem_list(signals)
    out += elem_list(components)
    out += bytes([255])  # no sch_items
    out += elem_list(board_items)
    # Minimal settings block for version 0x2320
    out += bytes(16 + 16 + 52 + 12 + 40 + 40 + 20 + 29 + 29)
    out += struct.pack('<I', 0)  # recs
    out += struct.pack('<I', 0)  # counted strings
    out += bytes(30) + lstr("")
    out += struct.pack('<H', 0)  # route_layers
    out += struct.pack('<I', 0)  # prop_strs
    out += struct.pack('<I', 0)  # padstacks
    out += struct.pack('<I', 0)  # u32
    out += struct.pack('<I', 0)  # counted strings
    out += bytes(100 + 13 + 208)
    for _ in range(16): out += lstr("")
    out += bytes([0]) + lstr("") + lstr("") + bytes(22 + 15) + lstr("") + lstr("")
    out += struct.pack('<I', 0)  # recs9
    out += bytes([0])
    for _ in range(100): out += lstr("")  # sheet_names
    for _ in range(32): out += lstr("")
    out += bytes([0])
    return bytes(out)

MM = 1_000_000
files = []
def emit(name, blob):
    p = os.path.join(T, name)
    open(p, 'wb').write(blob)
    files.append(p)

# Case 1: Basic 2-layer board with outline, SMD resistor, PTH header, track, via
outline = [
    make_line(0, 0, 40*MM, 0, int(0.15*MM), 23),
    make_line(40*MM, 0, 40*MM, 30*MM, int(0.15*MM), 23),
    make_line(40*MM, 30*MM, 0, 30*MM, int(0.15*MM), 23),
    make_line(0, 30*MM, 0, 0, int(0.15*MM), 23),
]
r1 = make_component(1, "R", 1, "10k", [
    make_package(10*MM, 15*MM, "R0805", layer=21, bottom=0, direction=0.0, comp=1),
    make_pad(9*MM, 15*MM, int(1.0*MM), int(1.2*MM), 0, 2, 16, number=1, sig=1, comp=1),
    make_pad(11*MM, 15*MM, int(1.0*MM), int(1.2*MM), 0, 2, 16, number=2, sig=2, comp=1),
    make_line(9*MM, 16*MM, 11*MM, 16*MM, int(0.15*MM), 21, comp=1),
])
j1 = make_component(2, "J", 1, "HDR2", [
    make_package(25*MM, 15*MM, "HDR1X2", layer=21, bottom=0, direction=90.0, comp=2),
    make_pad(25*MM, 15*MM, int(1.8*MM), int(1.8*MM), int(1.0*MM), 0, 16, number=1, sig=1, comp=2),
    make_pad(25*MM, 17540000, int(1.8*MM), int(1.8*MM), int(1.0*MM), 1, 16, number=2, sig=2, comp=2),
])
sig1 = make_signal(1, "VCC", [
    make_line(9*MM, 15*MM, 20*MM, 15*MM, int(0.25*MM), 16, sig=1),
    make_pad(20*MM, 15*MM, int(0.8*MM), int(0.8*MM), int(0.4*MM), 0, 16, number=0, sig=1),
    make_line(20*MM, 15*MM, 25*MM, 15*MM, int(0.25*MM), 2, sig=1),
])
sig2 = make_signal(2, "GND", [
    make_line(11*MM, 15*MM, 25*MM, 17540000, int(0.3*MM), 16, sig=2),
])
emit("basic.t3001", build_t3001(signals=[sig1, sig2], components=[r1, j1], board_items=outline))

# Case 2: Special pads (oval, rounded rect, octagon, slotted PTH, NPTH, free mounting hole) + back-side footprint
u1 = make_component(1, "U", 1, "TEST", [
    make_package(15*MM, 15*MM, "SPECIAL", layer=7, bottom=1, direction=180.0, comp=1),
    make_pad(10*MM, 15*MM, int(1.6*MM), int(1.0*MM), 0, 3, 2, number=1, sig=1, comp=1),
    make_pad(14*MM, 15*MM, int(1.6*MM), int(1.2*MM), 0, 2, 2, number=2, sig=1, comp=1, props=[("RECT_ROUNDED", "40")]),
    make_pad(18*MM, 15*MM, int(2.0*MM), int(1.4*MM), int(0.8*MM), 3, 2, number=3, sig=1, comp=1, props=[("SLOT_HOLE", str(int(1.4*MM)))]),
    make_pad(22*MM, 15*MM, int(0.5*MM), int(0.5*MM), int(2.2*MM), 0, 2, number=4, sig=0, comp=1),  # NPTH
])
free_hole = make_pad(35*MM, 25*MM, int(3.5*MM), int(3.5*MM), int(2.0*MM), 0, 16, number=1, sig=0)
emit("pads_back.t3001", build_t3001(signals=[make_signal(1, "NET1")], components=[u1], board_items=outline + [free_hole]))

def make_text(x, y, text, height, width, layer, direction=0.0, weight=15, no_auto=0, mirrored=0, func=0, font="", flags=0, props=()):
    return (base(8, x=x, y=y, layer=layer, flags=flags, props=props)
            + lstr(text)
            + struct.pack('<iifBBBB', height, width, direction, weight, no_auto, mirrored, func)
            + lstr(font))

# Case 3: Graphics (arcs, circles, triangles, rects, discs, fiducials) + copper arc track
gfx = outline + [
    make_arc(10*MM, 10*MM, 10*MM, 10*MM, 10*MM, 10*MM, 3*MM, int(0.2*MM), 0.0, 360.0, 21),
    make_arc(20*MM, 10*MM, 15*MM, 15*MM, 15*MM, 10*MM, 5*MM, int(0.2*MM), 0.0, 90.0, 21),
    make_tri(25*MM, 20*MM, 30*MM, 20*MM, 27*MM, 25*MM, 21),
    make_rect(32*MM, 20*MM, 4*MM, 3*MM, 21, direction=0.0),
    make_disc(35*MM, 10*MM, 2*MM, 21),
    make_fiducial(8*MM, 8*MM, 3, int(1.0*MM), int(0.1*MM), 16),
    make_fiducial(12*MM, 8*MM, 0, int(1.5*MM), int(0.1*MM), 21),
]
arc_sig = make_signal(1, "ARC_NET", [
    make_arc(25*MM, 10*MM, 20*MM, 15*MM, 20*MM, 10*MM, 5*MM, int(0.25*MM), 0.0, 90.0, 16, sig=1),
])
emit("graphics_arcs.t3001", build_t3001(signals=[arc_sig], components=[], board_items=gfx))

# Case 4: Copper pour areas, keepout zones, and board text
# Layer 14 = AREA_TOP (func 40), Layer 15 = DELETION_TOP (func 33)
pour_sig = make_signal(1, "GND", [
    make_rect(5*MM, 5*MM, 15*MM, 10*MM, 14, sig=1),
])
keepout_and_text = outline + [
    make_rect(8*MM, 8*MM, 4*MM, 4*MM, 15),
    make_text(10*MM, 22*MM, "REV A", int(1.5*MM), int(1.2*MM), 21),
]
emit("pours_text.t3001", build_t3001(signals=[pour_sig], components=[], board_items=keepout_and_text))

# Case 5: Quadratic Bezier splines (board silkscreen, copper with net, Edge.Cuts, front & back footprints)
spline_outline = [
    make_line(0, 0, 40*MM, 0, int(0.15*MM), 23),
    make_line(40*MM, 0, 40*MM, 30*MM, int(0.15*MM), 23),
    make_spline(40*MM, 30*MM, 0, 30*MM, 20*MM, 36*MM, int(0.15*MM), 23),
    make_line(0, 30*MM, 0, 0, int(0.15*MM), 23),
]
sp_fp_front = make_component(1, "U", 1, "FRONT", [
    make_package(12*MM, 12*MM, "SP_FRONT", layer=21, bottom=0, direction=90.0, comp=1),
    make_pad(12*MM, 12*MM, int(1.0*MM), int(1.0*MM), 0, 0, 16, number=1, sig=1, comp=1),
    make_spline(10*MM, 10*MM, 14*MM, 10*MM, 12*MM, 15*MM, int(0.15*MM), 21, comp=1),
])
sp_fp_back = make_component(2, "U", 2, "BACK", [
    make_package(28*MM, 12*MM, "SP_BACK", layer=7, bottom=1, direction=45.0, comp=2),
    make_pad(28*MM, 12*MM, int(1.0*MM), int(1.0*MM), 0, 0, 2, number=1, sig=1, comp=2),
    make_spline(26*MM, 10*MM, 30*MM, 10*MM, 28*MM, 14*MM, int(0.12*MM), 7, comp=2),
])
sp_sig = make_signal(1, "SIG_SPLINE", [
    make_spline(5*MM, 5*MM, 20*MM, 5*MM, 12*MM, 10*MM, int(0.25*MM), 16, sig=1),
])
sp_board = spline_outline + [
    make_spline(4*MM, 20*MM, 18*MM, 24*MM, 10*MM, 28*MM, int(0.2*MM), 21),
]
emit("splines.t3001", build_t3001(signals=[sp_sig], components=[sp_fp_front, sp_fp_back], board_items=sp_board))

# Case 6: Free spline without Edge.Cuts (tests ComputeBoundingBox(false) shift fallback)
emit("no_outline_spline.t3001", build_t3001(board_items=[
    make_spline(4*MM, 20*MM, 18*MM, 24*MM, 10*MM, 28*MM, int(0.2*MM), 21),
]))

# Case 7: No Edge.Cuts with semicircular copper arc track (apex above endpoints) and offset pad left of anchor
arc_apex_sig = make_signal(1, "ARC_APEX", [
    make_arc(20*MM, 10*MM, 10*MM, 10*MM, 15*MM, 10*MM, 5*MM, int(0.4*MM), 0.0, 180.0, 16, sig=1),
])
off_pad_fp = make_component(1, "U", 1, "OFFPAD", [
    make_package(15*MM, 10*MM, "OFFPAD", layer=21, bottom=0, direction=0.0, comp=1),
    make_pad(5*MM, 10*MM, int(2.0*MM), int(1.0*MM), 0, 2, 16, number=1, sig=1, comp=1),
])
emit("no_outline_arc_pad.t3001", build_t3001(signals=[arc_apex_sig], components=[off_pad_fp]))

# Case 8: Edge.Cuts inside a footprint (tests footprint Edge.Cuts in GetBoardEdgesBoundingBox pass)
edge_fp = make_component(1, "M", 1, "MECH", [
    make_package(10*MM, 10*MM, "MECH", layer=21, bottom=0, direction=0.0, comp=1),
    make_line(2*MM, 4*MM, 22*MM, 4*MM, int(0.2*MM), 23, comp=1),
    make_line(22*MM, 4*MM, 22*MM, 14*MM, int(0.2*MM), 23, comp=1),
    make_line(22*MM, 14*MM, 2*MM, 14*MM, int(0.2*MM), 23, comp=1),
    make_line(2*MM, 14*MM, 2*MM, 4*MM, int(0.2*MM), 23, comp=1),
])
emit("fp_edge_cuts.t3001", build_t3001(components=[edge_fp]))

# Case 9: Standalone visible board text without Edge.Cuts (tests b.words in ComputeBoundingBox(false))
emit("no_outline_text.t3001", build_t3001(board_items=[
    make_text(10*MM, 22*MM, "REV A", int(1.5*MM), int(1.2*MM), 21),
]))

# Case 10: TrueType outline fonts (regular, bold, italic, bold+italic, rotated, mirrored, right-aligned, missing fallback)
emit("truetype_fonts.t3001", build_t3001(board_items=outline + [
    make_text(5*MM, 24*MM, "DejaVu Regular", int(1.8*MM), int(1.2*MM), 21, weight=10, font="DejaVu Sans"),
    make_text(5*MM, 20*MM, "DejaVu Bold", int(1.8*MM), int(1.2*MM), 21, weight=16, font="DejaVu Sans"),
    make_text(5*MM, 16*MM, "DejaVu Italic", int(1.8*MM), int(1.2*MM), 21, weight=10, font="DejaVu Sans", props=[("ITALIC", "yes")]),
    make_text(5*MM, 12*MM, "DejaVu BI", int(1.8*MM), int(1.2*MM), 21, weight=18, font="DejaVu Sans", props=[("ITALIC", "yes")]),
    make_text(25*MM, 10*MM, "Rot90", int(1.5*MM), int(1.0*MM), 21, direction=90.0, weight=10, font="DejaVu Sans"),
    make_text(30*MM, 10*MM, "MirBack", int(1.5*MM), int(1.0*MM), 7, weight=10, mirrored=1, font="DejaVu Sans"),
    make_text(35*MM, 20*MM, "RightTTF", int(1.5*MM), int(1.0*MM), 21, weight=10, font="DejaVu Sans", props=[("TEXT_RIGHT_X", str(42*MM)), ("TEXT_RIGHT_Y", str(20*MM))]),
    make_text(5*MM, 6*MM, "MissingFallback", int(1.5*MM), int(1.0*MM), 21, weight=10, font="NoSuchTargetFont"),
]))

bad = subprocess.run([sys.executable, HERE + '/pads_import.py', *sys.argv[1:3], *files], env=dict(os.environ, ONLY='')).returncode
if not bad:
    shutil.rmtree(T)
sys.exit(bad)
