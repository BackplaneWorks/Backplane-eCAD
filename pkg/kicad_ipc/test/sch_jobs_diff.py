"""Head-to-head live IPC parity for all 7 `kiapi.schematic.jobs.RunSchematicJobExport*` RPCs against KiCad 17.4.

Usage: [ONLY=Svg,BOM] python3 pkg/kicad_ipc/test/sch_jobs_diff.py SERVER_BINARY [SCHEMATIC.kicad_sch ...]
"""
import os, re, sys, tempfile, time, zlib
from collections import Counter
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "test/parity"))
from kipc import *
from check_tasks import Project
import ps_diff

C = "kiapi.common.commands."
J = "kiapi.schematic.jobs.RunSchematicJobExport"

PLOT_ON = "plot_drawing_sheet: true use_background_color: true plot_all: true "

# (job, output_rel, request_text)
JOBS = [
    # Svg
    ("Svg", "out/", "plot_settings { %s }" % PLOT_ON),
    ("Svg", "out/", "plot_settings { plot_all: true black_and_white: true show_hop_over: true plot_pages: [\"1\"] }"),
    ("Svg", "out/", "plot_settings { %s theme: \"KiCad Classic\" }" % PLOT_ON),
    # Dxf
    ("Dxf", "out/", "plot_settings { %s }" % PLOT_ON),
    ("Dxf", "out/", "plot_settings { plot_all: true plot_pages: [\"1\"] }"),
    # Pdf
    ("Pdf", "out.pdf", "plot_settings { %s } property_popups: true hierarchical_links: true include_metadata: true" % PLOT_ON),
    ("Pdf", "out.pdf", "plot_settings { plot_all: true black_and_white: true plot_pages: [\"1\"] }"),
    # Ps
    ("Ps", "out/", "plot_settings { %s }" % PLOT_ON),
    ("Ps", "out/", "plot_settings { plot_all: true black_and_white: true plot_pages: [\"1\"] }"),
    # Png
    ("Png", "out/", "plot_settings { %s } dpi: 150 plot_background_color: true" % PLOT_ON),
    ("Png", "out/", "plot_settings { plot_all: true black_and_white: true plot_pages: [\"1\"] } dpi: 100 antialiasing: AAM_NONE"),
    ("Png", "out/", "plot_settings { plot_all: true } dpi: 20"),
    # Netlist
    ("Netlist", "out.net", "format: SNF_KICAD_SEXPR"),
    ("Netlist", "out.xml", "format: SNF_KICAD_XML"),
    ("Netlist", "out.cir", "format: SNF_SPICE"),
    ("Netlist", "out.net", ""),
    # BOM
    ("BOM", "out.csv", 'fields { preset_name: "Grouped By Value" } group_symbols: true'),
    ("BOM", "out.csv", 'format { preset_name: "CSV" } fields { preset_name: "Grouped By Value" } group_symbols: true'),
    ("BOM", "out.csv", 'format { preset_name: "Semicolons" keep_tabs: true } fields { fields { name: "Reference" label: "Ref" } fields { name: "Value" label: "Val" group_by: true } sort_field: "Value" sort_direction: BSD_DESCENDING filter: "R?*" filter_scope: BFS_REFERENCE } exclude_dnp: true group_symbols: true'),
    ("BOM", "out.csv", 'format { field_delimiter: ";" string_delimiter: "\'" ref_delimiter: " " ref_range_delimiter: "" include_byte_order_mark: true } fields { fields { name: "Reference" label: "R" } fields { name: "Value" label: "V" } filter: "10" filter_scope: BFS_ALL }'),
    ("BOM", "out.csv", ""),
    # Names in the output path
    ("Svg", "${PROJECTNAME}-${TITLE}-${NOPE}/", "plot_settings { plot_all: true }"),
    ("Dxf", "$(PROJECTNAME)-${REVISION}/", "plot_settings { plot_all: true }"),
    ("Pdf", "${PROJECTNAME}-${TITLE}.pdf", "plot_settings { plot_all: true }"),
    ("Ps", "${PROJECTNAME}/", "plot_settings { plot_all: true }"),
    ("Png", "${PROJECTNAME}/", "plot_settings { plot_all: true } dpi: 100"),
    ("Netlist", "${PROJECTNAME}-${TITLE}-${NOPE}.net", "format: SNF_KICAD_SEXPR"),
    ("BOM", "${PROJECTNAME}-${TITLE}-${NOPE}.csv", 'fields { preset_name: "Grouped By Value" } group_symbols: true'),
]

if os.environ.get("ONLY"):
    JOBS = [j for j in JOBS if j[0] in os.environ["ONLY"].split(",")]

OWN = re.compile(rb"Generat|GENERAT|Creat|CREAT|<date>|\(date |%%CreationDate|\d{4}[-/]\d\d[-/]\d\d")

def metadata(line):
    if b"GenerationSoftware" in line or b"SoftwarePackage" in line or line.startswith(b"G04 Created by "):
        return False
    return OWN.search(line)



def normalize_file(path, top):
    with open(path, "rb") as f:
        b = f.read().replace(top.encode(), b"DIR")
    if path.endswith(".png"):
        from PIL import Image
        with Image.open(path) as im:
            return ("png", im.size, im.convert("RGB").tobytes())
    if path.endswith(".pdf"):
        out = []
        for m in re.finditer(rb"stream\r?\n(.*?)endstream", b, re.S):
            try:
                out.append(zlib.decompressobj().decompress(m.group(1)))
            except zlib.error:
                pass
        return ("pdf", len(out), sum(len(s) for s in out))
    if path.endswith(".ps"):
        h, items = ps_diff.drawn(b.decode("latin1"))
        return ("ps", h, Counter(items))
    if path.endswith(".dxf"):
        # Compare entity kinds and coordinate counts (DXF formatting/handles differ between writers).
        ls = [s.strip() for s in b.splitlines()]
        ents = [ls[i + 1] for i in range(0, len(ls) - 1, 2) if ls[i] == b"0" and ls[i + 1] in (b"LINE", b"CIRCLE", b"ARC", b"LWPOLYLINE", b"POLYLINE", b"MTEXT", b"TEXT", b"SOLID")]
        return ("dxf", sorted(ents))
    if path.endswith(".svg"):
        b = re.sub(rb"<title>.*?</title>|<desc>.*?</desc>", b"", b, flags=re.S)
        b = re.sub(rb">\s*<", b">\n<", b)
    b = re.sub(rb"(?<= date )\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(?:[+-]\d\d:\d\d|Z)?", b"TIME", b)
    lines = [s.strip() for s in b.splitlines() if s.strip() and not metadata(s)]
    return ("lines", lines)


def same_content(name, a, b):
    if a[0] != b[0]:
        return False
    if a[0] == "ps":
        return a[1] == b[1] and a[2] == b[2]
    if a[0] == "dxf":
        return len(a[1]) > 0 and a[1] == b[1]
    if a[0] == "png":
        if a[1] != b[1]:
            return False
        import numpy as np
        x = np.frombuffer(a[2], np.uint8).reshape(-1, 3).astype(int)
        y = np.frombuffer(b[2], np.uint8).reshape(-1, 3).astype(int)
        return (abs(x - y).max(axis=1) > 96).mean() < 0.002
    if a[0] == "pdf":
        # Same stream count and non-empty PDF streams.
        return a[1] > 0 and b[1] > 0 and a[1] == b[1]
    if name.endswith(".svg"):
        return sorted(a[1]) == sorted(b[1])
    return a[1] == b[1]


def run_sch(server, sch_path):
    bad = []
    with tempfile.TemporaryDirectory(prefix="schjobs-", dir=os.environ.get("BP_TMP")) as root:
        sides = [
            Project("k", [RUNTIME + "/bin/kicad-cli", "api-server"], root, Path(sch_path)),
            Project("b", [server], root, Path(sch_path)),
        ]
        try:
            docs = [s.open(1, s.path) for s in sides]

            for n, (job, where, settings) in enumerate(JOBS):
                got = []
                for s, doc_bytes in zip(sides, docs):
                    jdir = os.path.join(s.dir, f"job{n}")
                    os.makedirs(jdir)
                    out_p = os.path.join(jdir, where)
                    rest = encode(J + job, settings) if settings else b""
                    req = ld(1, ld(1, doc_bytes) + ld(2, out_p)) + rest
                    st, said, kind, data = s.ask(J + job, req)
                    rep = decode(kind, data).replace(jdir, "ROOT").replace(s.dir, "DIR") if kind else ""
                    files = {}
                    for at, _, names in os.walk(jdir):
                        for fn in names:
                            fp = os.path.join(at, fn)
                            files[os.path.relpath(fp, jdir)] = normalize_file(fp, s.dir)
                    got.append((st, said, rep, files))
                (kst, ksaid, krep, kf), (bst, bsaid, brep, bf) = got
                why = []
                if kst != bst:
                    why.append(f"status k={kst} ({ksaid}) != b={bst} ({bsaid})")
                elif kst != "AS_OK":
                    if ksaid != bsaid:
                        why.append(f"err k={ksaid!r} != b={bsaid!r}")
                else:
                    if krep != brep:
                        why.append(f"answer k={krep!r} != b={brep!r}")
                    if set(kf) != set(bf):
                        why.append(f"files k={sorted(kf)} != b={sorted(bf)}")
                    else:
                        for fn in sorted(kf):
                            if not same_content(fn, kf[fn], bf[fn]):
                                why.append(f"{fn} content differs ({kf[fn][0]} vs {bf[fn][0]})")
                if why:
                    bad.append((f"{n} {job} {where} {settings[:55]}", "; ".join(why)))
                else:
                    print(f"PASS [{n}] {job} ({kst}, {len(kf)} files)")
        finally:
            for s in sides:
                s.p.kill()
                s.p.wait()
    return bad


if __name__ == "__main__":
    server = sys.argv[1]
    if len(sys.argv) > 2:
        schs = sys.argv[2:]
    else:
        repo = next(p for p in Path(__file__).resolve().parents if (p / ".ref/Backplane_KiCad").is_dir())
        schs = [str(repo / ".ref/Backplane_KiCad/demos/complex_hierarchy/complex_hierarchy.kicad_sch")]
    total_bad = 0
    for sch in schs:
        bad = run_sch(server, sch)
        for label, why in bad:
            print(f"FAIL {os.path.basename(sch)} [{label}]: {why}")
        total_bad += len(bad)
    total = len(schs) * len(JOBS)
    print(f"\nsch_jobs_diff: {total - total_bad}/{total} passed")
    sys.exit(1 if total_bad else 0)
