#!/usr/bin/env python3
"""Texts in outline fonts with a bar over them, whose stored outline is stale: upgrade, downgrade and refilled zones
around such knockout texts against KiCad.

usage: [KICAD_11_CLI=...] overlined_letters.py OURS KICAD [FONT...]

Refilled zones are compared with KiCad 11: like it, and unlike 17.5, ours leaves no bridge thinner than the minimum width
between two clearances.

KiCad 17.4 crashes on such a text without a thickness, so all have one. Takes fonts that are installed here (DejaVu Sans by default). Exits 1 on any difference.
"""
import os, re, shutil, subprocess, sys, tempfile

HEAD = ('(kicad_pcb (version 20241229) (generator "pcbnew") (generator_version "9.0") (general (thickness 1.6)) (paper "A3") '
        '(layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (7 "B.SilkS" user) (25 "Edge.Cuts" user)) (setup) (net 0 "") (net 1 "A")\n')
WORDS = ["~{RST}", "~{A}", "x~{RST}y", "~{A}~{B}", "~{A_{2}}", "RST", "~{A}\\nB~{C}", "~{ }"]
FORMS = [(0.8, 0.7, 0.16, 0, ""), (1, 2, 0.3, 0, "(justify left mirror)"), (2, 1, 0.15, 33, "(justify right top)"), (1.5, 1.5, 0.21, 270, ""), (1, 1, 0.0002, 180, "(justify bottom)")]
ID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")


def text(n, word, form, font, bold, layer, x, y):
    h, w, pen, turn, just = form
    return (f'(gr_text "{word}" (at {x} {y} {turn}) (layer "{layer.split()[0]}"{" knockout" if "knockout" in layer else ""}) (uuid "00000000-0000-4000-8000-{n:012x}") '
            f'(effects (font (face "{font}") (size {h} {w}) (thickness {pen}){" (bold yes)" if bold else ""}) {just}) (render_cache "{word}" {turn} (polygon (pts (xy {x} {y}) (xy {x + 1} {y}) (xy {x + 1} {y + 1})))))\n')


def texts(font, layer):
    n, out = 0, ""
    for i, word in enumerate(WORDS):
        for k, form in enumerate(FORMS):
            for bold in (False, True):
                n += 1
                out += text(n, word, form, font, bold, layer.replace("F.", "B.") if "mirror" in form[4] else layer, 20 + 15 * (2 * k + bold), 20 + 15 * i)
    return out, n


def main():
    ours, kicad = map(os.path.abspath, sys.argv[1:3])
    eleven = os.environ.get("KICAD_11_CLI")
    bad = 0
    for font in sys.argv[3:] or ["DejaVu Sans"]:
        plain, n = texts(font, "F.SilkS")
        dug, _ = texts(font, "F.Cu knockout")
        zones = "".join(f'(zone (net 1) (net_name "A") (layer "{l}.Cu") (uuid "00000000-0000-4000-8000-00000000{l}001") (hatch edge 0.5) (connect_pads (clearance 0.3)) (min_thickness 0.25) (fill yes (thermal_gap 0.5) (thermal_bridge_width 0.5) (island_removal_mode 1) (island_area_min 0)) '
                        '(polygon (pts (xy 5 5) (xy 175 5) (xy 175 140) (xy 5 140))))\n'.replace("{l}", l) for l in ("F", "B")).replace("0000F001", "00000f01").replace("0000B001", "00000b01")
        for name, body, command, made in (("upgrade", plain, "pcb upgrade --force in.kicad_pcb", "in"), ("downgrade 10.0", plain, "pcb downgrade --force --target 10.0 -o out.kicad_pcb in.kicad_pcb", "out"),
                                          ("downgrade 9.0", plain, "pcb downgrade --force --target 9.0 -o out.kicad_pcb in.kicad_pcb", "out"), ("import", plain, "pcb import -o out.kicad_pcb in.kicad_pcb", "out"),
                                          ("refilled zones", dug + zones, "pcb drc --refill-zones --save-board -o drc.txt in.kicad_pcb", "in")):
            got, pours = [], "zones" in name
            if pours and not eleven:
                print(f"{font}, {name}: not compared, KICAD_11_CLI is not set")
                continue
            for tool in (ours, eleven if pours else kicad):
                d = tempfile.mkdtemp(prefix="bars-")
                source = HEAD + body + ")\n"
                open(f"{d}/in.kicad_pcb", "w").write(source)
                r = subprocess.run([tool, *command.split()], cwd=d, capture_output=True, text=True, env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1"))
                out = open(f"{d}/{made}.kicad_pcb").read() if os.path.exists(f"{d}/{made}.kicad_pcb") else (r.stdout + r.stderr)[-300:]
                got.append(ID.sub(lambda m: m[0] if m[0] in source else "NEW", out))
                shutil.rmtree(d)
            pick = lambda s, head: re.findall(r"\n\t\(" + head + r"\b.*?\n\t\)", s, re.S)
            head = "zone" if "zones" in name else "gr_text"
            a, b = (pick(s, head) for s in got)
            wrong = [(x, y) for x, y in zip(a, b) if x != y]
            # Around letters single points of a fill lie elsewhere on straight edges, with and without bars: its islands and area count.
            area = lambda s: [round(abs(sum(p[0] * q[1] - q[0] * p[1] for p, q in zip(r, r[1:] + r[:1]))) / 2, 6) for r in ([tuple(map(float, q)) for q in re.findall(r"\(xy (\S+) ([^)]+)\)", f)] for f in re.findall(r"\(filled_polygon.*?\n\t\t\)", s, re.S))]
            if not b: sys.exit(f"KiCad wrote nothing to compare: {got[1]}")
            ok = got[0] == got[1] or len(a) == len(b) and not wrong
            if head == "zone":
                (p, q), wrong = (area(s) for s in got), []
                ok = len(p) == len(q) and abs(sum(p) - sum(q)) < 0.005
                print(f"{font}: {len(p)} islands of {sum(p):.4f} mm2, in KiCad 11 {len(q)} of {sum(q):.4f}")
            bad += not ok
            print(f"{font}, {name}: {'the same' if ok else f'{len(wrong)} of {len(b)} differ (ours has {len(a)})'}")
            for x, y in wrong[:2]:
                i = next(i for i, (p, q) in enumerate(zip(x.split("\n") + [""], y.split("\n") + [""])) if p != q)
                print("   ", " ".join(y.split())[:150]); print("    ours ", " ".join(x.split("\n")[i:i + 2])[:200]); print("    KiCad", " ".join(y.split("\n")[i:i + 2])[:200])
    return bad > 0


if __name__ == "__main__":
    sys.exit(main())
