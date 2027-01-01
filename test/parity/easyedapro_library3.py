#!/usr/bin/env python3
"""sym/fp upgrade of libraries of EasyEDA's professional edition, third version (.elibz2), against kicad-cli.

    easyedapro_library3.py CLI KICAD_CLI [PROJECT.epro2 | FOLDER ...]      KEEP=FOLDER keeps the libraries

Makes small libraries for what few real ones have: devices with one symbol, equal names, deleted things, power symbols,
bodies, damaged files. From every project it makes one with and one without the devices. foreign_library_diff.py compares."""
import json, os, subprocess, sys, tempfile, zipfile
from pathlib import Path

CLI, KICAD = map(os.path.abspath, sys.argv[1:3])
HERE = Path(__file__).resolve().parent


def head(kind, uuid):
    return '{"type":"DOCHEAD"}||' + json.dumps({"docType": kind, "uuid": uuid}) + "|"


def row(kind, name="", ticket=1, **body):
    return json.dumps({"type": kind, "ticket": ticket, "id": name}) + "||" + (json.dumps(body, ensure_ascii=False) if body else "") + "|"


def pin(k, x, number, name, **more):
    at = f"p{k}"
    return [row("PIN", at, partId="A.1", x=x, y=10 * k, length=20, rotation=more.get("turn", 0), pinShape=more.get("shape", "NONE")),
            row("ATTR", at + "n", parentId=at, partId="A.1", key="Pin Name", value=name, valueVisible=True),
            row("ATTR", at + "m", parentId=at, partId="A.1", key="Pin Number", value=number, valueVisible=more.get("seen", True)),
            row("ATTR", at + "t", parentId=at, partId="A.1", key="Pin Type", value=more.get("type", "IN"))]


def symbol(uuid, title="S", kind=2, *more, **words):
    return [head("SYMBOL", uuid), row("META", "META", title=title, docType=kind, **words), row("CANVAS", "CANVAS", originX=0, originY=0),
            row("PART", "A.1", title="A.1"), row("ATTR", "d", partId="A.1", key="Designator", value="U?", valueVisible=True),
            row("RECT", "r", partId="A.1", dotX1=-20, dotY1=30, dotX2=20, dotY2=-30, strokeWidth=1),
            *pin(1, -40, "1", "IN1"), *pin(2, -40, "2", "", type="OUT", turn=180), *more]


def pad(name, x, **more):
    return row("PAD", "pad" + name, layerId=more.get("layer", 1), num=name, centerX=x, centerY=0, padAngle=0, hole=more.get("hole"),
               defaultPad={"padType": more.get("shape", "RECT"), "width": 40, "height": 60, "radius": 0})


def print_(uuid, title="F", *more):
    return [head("FOOTPRINT", uuid), row("META", "META", title=title), row("CANVAS", "CANVAS", originX=5, originY=7), row("ATTR", "a", key="Designator", value="R?"),
            pad("1", -50), pad("2", 50), row("POLY", "l", layerId=3, width=6, path=[-80, 50, "L", 80, 50]), *more]


def device(uuid, title, sym="", fp="", **more):
    a = {k: v for k, v in {"Symbol": sym, "Footprint": fp}.items() if v}
    return uuid, {"uuid": uuid, "title": title, "attributes": {**a, **more.pop("attributes", {})}, **more}


def meta(*names, **more):
    return {u: {"uuid": u, "title": t, **more} for u, t in names}


def pack(path, lines, sym=None, fp=None, dev=None, **more):
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        put = lambda n, d: z.writestr(zipfile.ZipInfo(n, (2024, 1, 2, 3, 4, 6)), d)
        for name, text in more.get("first", {}).items():
            put(name, text)
        for n, index in more.get("indexes", {"device2.json": {"devices": dict(dev or []), "symbols": sym or {}, "footprints": fp or {}}}).items():
            put(n, index if isinstance(index, str) else json.dumps(index))
        for n, rows in (lines if isinstance(lines, dict) else {"lib.elibu": lines}).items():
            put(n, "\n".join(rows))


def small(to):
    made = lambda n, *a, **k: pack(to / f"{n}.elibz2", *a, **k)
    s, f = symbol("s1", "Chip"), print_("f1", "SOP")
    both = dict(sym=meta(("s1", "Chip")), fp=meta(("f1", "SOP")))
    made("plain", s + f, **both)
    made("onlysymbols", s, sym=both["sym"])
    made("onlyprints", f, fp=both["fp"])
    made("noindex", s + f, indexes={})
    made("nodocs", {}, **both)
    made("emptyindex", s + f, indexes={"symbol2.json": {}})
    made("listindex", s + f, indexes={"symbol2.json": []})
    made("badindex", s + f, indexes={"symbol2.json": "{"})
    made("indexes", s + f, indexes={"symbol2.json": {"symbols": meta(("s1", "From symbols"))}, "footprint2.json": {"footprints": meta(("f1", "From prints")), "symbols": {}},
                                    "in/Device2.json": {"symbols": meta(("s1", "Later"))}})
    made("folders", {"a/b/LIB.ELIBU": s, "other.elibu": f, "notes.txt": ["hello"]}, **both)
    made("names", s + symbol("s2", "x") + symbol("s3", "x") + f + print_("f0") + print_("f3"), sym=meta(("s1", "Chip"), ("s2", "Chip"), ("s3", "")), fp=meta(("f1", "SOP/8:a"), ("f0", "SOP/8:a")))
    made("shown", s + f, sym=meta(("s1", "Chip"), display_title="Shown 5% µA"), fp=meta(("f1", "SOP"), display_title="Shown\"x\""))
    made("twice", s + symbol("s1", "again", 2, row("CIRCLE", "c", partId="A.1", centerX=0, centerY=0, radius=5)) + f + print_("f1", "b", pad("3", 0)), **both)
    gone = [row("RECT", "r", 2), row("PIN", "p2", 2), row("PART", "zz", 1, title="B"), row("PART", "zz", 2)]
    made("deleted", symbol("s1", "Chip", 2, *gone) + print_("f1", "SOP", row("POLY", "l", 2), row("PAD", "pad2", 2), row("FILL", "q", 1)), **both)
    made("units", symbol("s1", "Two", 2, row("PART", "A.2", title="A.2"), row("RECT", "r2", partId="A.2", dotX1=0, dotY1=0, dotX2=9, dotY2=9),
                         row("PIN", "q", partId="A.2", x=5, y=5, length=10, rotation=90, pinShape="INVERTED"), row("ATTR", "q1", parentId="q", partId="A.2", key="Pin Number", value="12345678")), **both)
    shapes = [row("CIRCLE", "c", partId="A.1", centerX=1, centerY=2, radius=5.5, strokeStyle=1), row("ARC", "b", partId="A.1", startX=0, startY=0, referX=5, referY=5, endX=10, endY=0),
              row("BEZIER", "z", partId="A.1", controls=[0, 0, 5, 9, 10, 9, 15, 0]), row("POLY", "y", partId="A.1", points=[0, 0, 5, 5, 9, 0], strokeColor="#FF0000"),
              row("TEXT", "t", partId="A.1", x=3, y=4, rotation=90, value="Hello <b>x</b>"), row("ELLIPSE", "e", partId="A.1", centerX=0, centerY=0, radiusX=4, radiusY=8)]
    made("shapes", symbol("s1", "Shapes", 2, *shapes), sym=both["sym"])
    tags = {"parent_tag": {"name": "Parent"}, "child_tag": {"name": "Child"}}
    net = [row("ATTR", "g", partId="A.1", key="Global Net Name", value="VCC", valueVisible=True, x=3, y=4)]
    made("power", symbol("s1", "5V", 18, *net) + symbol("s2", "GND", 19, *net), sym=meta(("s1", "5V"), ("s2", "GND")))
    made("powerdevice", symbol("s1", "5V", 18, *net) + symbol("s2", "GND", 19), dev=[device("d1", "+5V", "s1", description="Five volts", tags=tags), device("d2", "GND", "s2")])
    words = {"Value": "10k", "Name": "={Value} R", "Manufacturer": "ACME", "Manufacturer Part": "A-1", "Description": "a part", "Datasheet": "https://x/y", "Supplier Part": "C1", "Tolerance": "5%", "Number": 7, "Flag": True}
    devs = [device("d1", "R 10k", "s1", "f1", attributes=words, description="a resistor of 25℃", tags=tags), device("d2", "R 10k", "s1", "lost"), device("d3", "No symbol", "", "f1"), device("d4", "Lost symbol", "nope"),
            device("d5", "", "s1"), device("d6", "Bare", "s1", tags=["a", "b"])]
    made("devices", s + f, dev=devs, **both)
    made("odddevice", s + f, dev=devs + [("d7", {"title": 5, "attributes": {"Symbol": "s1"}})], **both)
    made("listdevice", s + f, dev=devs + [("d0", [1]), ("d8", {"title": "x", "attributes": [1]})], **both)
    place = "100,200,300,10,20,30,1,2,3"
    for n, a in {"body": {"3D Model": "m1", "3D Model Title": "Body 1 ", "3D Model Transform": place}, "bodyname": {"3D Model": "m1"}, "bodyempty": {"3D Model": "m1", "3D Model Title": ""},
                 "bodyshort": {"3D Model": "m1", "3D Model Transform": "1,2"}, "bodywords": {"3D Model": "m1", "3D Model Transform": place.replace("20", "x")}}.items():
        made(n, s + f, dev=[device("d0", "other", "s1", "f2"), device("d1", "a", "s1", "f1", attributes=a), device("d2", "b", "s1", "f1", attributes={"3D Model": "m2"})], **both)
    made("pads", print_("f1", "P", pad("3", 0, shape="ELLIPSE", layer=12, hole={"holeType": "ROUND", "width": 20, "height": 20}), pad("4", 90, shape="OVAL", layer=2)), fp=both["fp"])
    made("bare", [head("FOOTPRINT", "f1"), head("SYMBOL", "s1")], **both)
    made("badline", s + f + ["{||{}|"], **both)
    made("badafter", {"a.elibu": s + f, "b.elibu": ["{||{}|"]}, **both)
    made("nohead", s[1:] + f, **both)
    made("noid", ['{"type":"DOCHEAD"}||{"docType":"SYMBOL"}|'] + f, **both)
    made("afterindex", {"b.elibu": s + f}, first={"a.elibu": "{||{}|"}, **both)
    made("windows", "\r\n".join(s + f).split("\n"), **both)
    made("UPPER", s + f, **both)
    os.rename(to / "UPPER.elibz2", to / "UPPER.ELIBZ2")


def of_project(path, to):
    lines, index = [], {"devices": {}, "symbols": {}, "footprints": {}}
    with zipfile.ZipFile(path) as z:
        for n in z.namelist():
            if not n.lower().endswith(".epru"):
                continue
            kind = uuid = None
            for l in z.read(n).decode("utf-8", "replace").splitlines():
                a, cut, b = l.removesuffix("|").partition("||")
                try:
                    a, b = json.loads(a), json.loads(b) if b else None
                except ValueError:
                    a, b = {}, None
                if a.get("type") == "DOCHEAD":
                    kind, uuid = (b or {}).get("docType"), (b or {}).get("uuid")
                if kind in ("SYMBOL", "FOOTPRINT", "BLOB"):
                    lines.append(l)
                if a.get("type") == "META" and b and uuid and kind in ("DEVICE", "SYMBOL", "FOOTPRINT"):
                    index[kind.lower() + "s"][uuid] = {**b, "uuid": uuid}
    name = path.stem.replace(" ", "_")
    pack(to / f"of_{name}.elibz2", lines, indexes={"device2.json": index})
    pack(to / f"bare_{name}.elibz2", lines, indexes={"symbol2.json": {**index, "devices": {}}})


with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as d:
    to = Path(os.environ.get("KEEP") or d)
    to.mkdir(exist_ok=True)
    small(to)
    given = [Path(p) for p in sys.argv[3:]]
    for p in [q for g in given for q in (sorted(g.glob("*.epro2")) if g.is_dir() else [g])]:
        try:
            of_project(p, to)
        except zipfile.BadZipFile:
            pass
    sys.exit(subprocess.run([sys.executable, HERE / "foreign_library_diff.py", CLI, to], env=dict(os.environ, KICAD_ORACLE_CLI=KICAD)).returncode)
