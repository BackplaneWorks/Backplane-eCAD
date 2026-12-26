#!/usr/bin/env python3
"""`sch import` of EasyEDA schematics with SVG drawings, ours against KiCad's.

    sch_easyeda_drawings.py path/to/kicad_cli

Puts drawings with texts, gradients and sloppy XML on a sheet and into a symbol, in EasyEDA Standard and Pro v2 and v3:
the ones written down here, and N more made up at random from SEED on (default 20 and 1). KEEP a folder to keep the
files in. KiCad takes the opacity of a gradient from a memory address, so about one filled shape in 256 is empty there.
"""
import base64, importlib.util, json, os, random, sys, tempfile, zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
Q = Path(os.environ.get("KICAD_QA", "/home/user/Documents/Backplane/kicad-blood/.ref/Backplane_KiCad/qa/data"))
spec = importlib.util.spec_from_file_location("sch_easyedapro_cases", HERE / "sch_easyedapro_cases.py")
cases = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cases)

HEAD = '<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="200" height="100" viewBox="0 0 200 100">'
STOPS = '<stop offset="0" stop-color="#f00"/><stop offset="1" stop-color="#00f"/>'
DRAWINGS = {
    "text": '<text x="10" y="40" font-size="20">Hello</text>',
    "fonts": '<text x="5" y="20" font-family="Arial" font-size="14">Arial AV</text><text x="5" y="40" font-family="\'Times New Roman\', serif" font-weight="bold" font-size="14">Times fi</text><text x="5" y="60" font-family="No Such" font-style="italic" font-size="14">None</text><text x="5" y="80" font-family="monospace" font-weight="300" font-size="14">mono</text>',
    "anchor": '<text x="100" y="30" text-anchor="middle" font-size="12">middle</text><text x="190" y="60" text-anchor="end" font-size="12">at end</text><text x="100" y="90" transform="rotate(20 100 90)" text-anchor="middle" font-size="12" fill="#0a0">turned</text>',
    "tspan": '<text x="10" y="20" font-size="12">one <tspan fill="red" font-weight="bold">two</tspan> three<tspan x="10" dy="15">next</tspan><tspan dx="5">more</tspan></text>',
    "places": '<text x="10 30 50" y="20 30" dx="0 2" font-size="12">abcdef</text><text x="10" y="60" dy="1 2 3 4" font-size="12">fi ffl office</text>',
    "blanks": '<text x="10" y="20" font-size="12">  a   b\n c </text><text x="10" y="50" font-size="12" xml:space="preserve">  a   b </text>',
    "entities": '<text x="10" y="20" font-size="12">a &lt; b &amp; c &#65;&#x3a9; &nope; &quot;</text><text x="10" y="50" font-size="12"><![CDATA[x < y & z]]></text>',
    "letters": '<text x="10" y="30" font-size="14">Größe Ω µ Привет</text><text x="10" y="60" font-size="14">中文电路</text>',
    "stroke": '<text x="10" y="50" font-size="40" fill="none" stroke="#00f" stroke-width="1">Ag</text>',
    "class": '<style>.a{font-family:serif;font-size:18px;fill:#c00}.b{fill:url(#g)}</style><linearGradient id="g">' + STOPS + '</linearGradient><text class="a" x="5" y="30">Classy</text><rect class="b" x="5" y="50" width="50" height="30"/>',
    "linear": '<defs><linearGradient id="g" x1="0" x2="1">' + STOPS + '</linearGradient></defs><rect x="10" y="10" width="80" height="50" fill="url(#g)"/><path d="M100 10 L180 20 L150 80 Z" fill="url(#g)" stroke="url(#g)" stroke-width="2"/>',
    "radial": '<radialGradient id="r" cx="50%" cy="50%" r="50%">' + STOPS + '</radialGradient><circle cx="50" cy="50" r="30" fill="url(#r)"/><line x1="100" y1="10" x2="180" y2="80" stroke="url(#r)" stroke-width="3"/>',
    "refers": '<defs><linearGradient id="a">' + STOPS + '</linearGradient><linearGradient id="b" xlink:href="#a"/><linearGradient id="c" xlink:href="#c"/><linearGradient id="d" href="#a"/></defs><rect x="5" y="5" width="30" height="30" fill="url(#b)"/><rect x="45" y="5" width="30" height="30" fill="url(#c)" stroke="red"/><rect x="85" y="5" width="30" height="30" fill="url(#d)" stroke="blue"/><rect x="125" y="5" width="30" height="30" fill="url(#none)" stroke="green"/>',
    "clip": '<defs><clipPath id="k"><rect x="0" y="0" width="50" height="50"/></clipPath><pattern id="p"/></defs><g clip-path="url(#k)" opacity="0.5"><rect x="10" y="10" width="80" height="50" fill="#0f0"/></g><rect x="100" y="10" width="50" height="50" fill="url(#p)" stroke="#000"/>',
    "lines": '<line x1="10" y1="10" x2="80" y2="33"/><line x1="10" y1="30" x2="80" y2="53" stroke="red" stroke-width="2" fill="none"/><polyline points="100,10 150,40" stroke="#00f"/><path d="M100 60 L150 60 Z" stroke="#0a0"/><path d="M10 80 C 40 60 60 99 90 80" fill-opacity="0"/><path d="M110 80 C 111 80 112 80 112.4 80" stroke="red" fill="none"/>',
    "outside": '<rect x="-60" y="-40" width="50" height="33.3" fill="red"/><text x="-90" y="-20" font-size="13">below</text>',
    "sloppy": '<g><rect x="10" y="10" width="50" height="40" fill=\'#f80\'><path d="M80 10 L120 60" stroke="red"></g><circle cx="150" cy="50" r="20" fill="#08f"/>',
    "quoted": '<text x="10" y="40" font-size="20" style="font-family:&quot;Arial&quot;;fill:#00f">Q</text><!-- <rect> --><rect x="50" y="20" width="20" height="20" fill="&quot;"/>',
}
FAMILIES = ["Arial", "sans-serif", "serif", "monospace", "Helvetica", "Verdana, sans-serif", "Times New Roman", "'Courier New'", "DejaVu Sans", "Noto Sans", "simsun", "Unknown Thing", "Liberation Serif, Arial"]


def number(r, low, high): return f"{r.uniform(low, high):.{r.randint(0, 3)}f}"


def made(r):
    color = lambda: r.choice(["none", "url(#g1)", "url(#g2)", "url(#no)", "red", "#%06x" % r.randrange(1 << 24), "#%03x" % r.randrange(4096), "rgb(10,200,30)"])
    out = [f'<defs><linearGradient id="g1">{STOPS}</linearGradient><radialGradient id="g2" xlink:href="#g{r.choice("13")}"/></defs>']
    def looks():
        a = [f'fill="{color()}"'] if r.random() < 0.7 else []
        if r.random() < 0.5: a += [f'stroke="{color()}"', f'stroke-width="{number(r, 0.2, 4)}"']
        if r.random() < 0.2: a.append(f'fill-opacity="{number(r, 0, 1)}"')
        if r.random() < 0.3: a.append(r.choice([f'transform="rotate({number(r, -90, 90)} 50 50)"', f'transform="translate({number(r, -20, 20)},{number(r, -9, 9)}) scale({number(r, 0.5, 1.5)})"', 'transform="matrix(1 0.2 -0.3 1.1 5 5)"']))
        return " ".join(a)
    def words():
        s = "".join(r.choice("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 .,-+()/%Ωµ°é") for _ in range(r.randint(1, 9)))
        return r.choice([s, s, s, "AVATAR To", "office ffi", "&lt;x&gt; &amp; y", "电阻 R1"])
    for _ in range(r.randint(1, 5)):
        kind = r.randrange(6)
        if kind < 3:
            a = [f'x="{number(r, 0, 150)}"', f'y="{number(r, 10, 95)}"', f'font-size="{r.choice([number(r, 4, 40), "12pt", "1.5em", "5mm"])}"']
            if r.random() < 0.7: a.append(f'font-family="{r.choice(FAMILIES)}"')
            if r.random() < 0.4: a.append(f'font-weight="{r.choice(["bold", "normal", "300", "500", "600", "900"])}"')
            if r.random() < 0.3: a.append(f'font-style="{r.choice(["italic", "oblique", "normal"])}"')
            if r.random() < 0.4: a.append(f'text-anchor="{r.choice(["start", "middle", "end"])}"')
            if r.random() < 0.2: a.append(f'dx="{number(r, -3, 3)} {number(r, -3, 3)}"')
            body = words()
            if r.random() < 0.4: body += f'<tspan {r.choice(["", "dy=%s15%s" % (chr(34), chr(34)), "font-weight=%sbold%s" % (chr(34), chr(34)), "x=%s20%s" % (chr(34), chr(34))])} {looks()}>{words()}</tspan>' + words()
            out.append(f'<text {" ".join(a)} {looks()}>{body}</text>')
        elif kind == 3: out.append(f'<rect x="{number(r, 0, 150)}" y="{number(r, 0, 60)}" width="{number(r, 5, 50)}" height="{number(r, 5, 40)}" {looks()}/>')
        elif kind == 4: out.append(f'<ellipse cx="{number(r, 20, 150)}" cy="{number(r, 20, 80)}" rx="{number(r, 3, 30)}" ry="{number(r, 3, 30)}" {looks()}/>')
        else: out.append(f'<path d="M{number(r, 0, 99)} {number(r, 0, 99)} L{number(r, 0, 199)} {number(r, 0, 99)} Q{number(r, 0, 199)} {number(r, 0, 99)} {number(r, 0, 199)} {number(r, 0, 99)}{r.choice(["", " Z"])}" {looks()}/>')
    return "\n".join(out)


def shapes_of(o):
    if isinstance(o, dict):
        if isinstance(o.get("shape"), list): yield o
        for v in o.values(): yield from shapes_of(v)
    elif isinstance(o, list):
        for v in o: yield from shapes_of(v)


def write(out, name, svg):
    u = "data:image/svg+xml;base64," + base64.b64encode(svg.encode()).decode()
    easy = json.load(open(Q / "eeschema/io/easyeda/easy_sdr_coax_power_supply.json"))
    page = max(shapes_of(easy), key=lambda s: len(s["shape"]))
    libs = [s for s in page["shape"] if s.startswith("LIB")][:2]
    page["shape"] = [libs[0] + f"#@$Pimage~1~1~1~0~1~300~200~70~40~{u}~1~1", libs[1], f"I~380~290~80~40~0~{u}~gge1~0~~"]
    json.dump(easy, open(out / f"{name}_std.json", "w"))
    z = zipfile.ZipFile(next(Q.glob("pcbnew/plugins/easyedapro/ProProject*.epro")))
    with zipfile.ZipFile(out / f"{name}_v2.epro", "w") as w:
        first = True
        for m in z.namelist():
            b = z.read(m)
            if m.endswith(".esym") and first:
                first = False
                b = b.rstrip(b"\r\n") + b"\r\n" + json.dumps(["OBJ", "pic1", "p.svg", 10.7, -13.4, 70, 40, 0, 1, u, 0]).encode()
            if m.endswith("/1.esch"): b = b.rstrip(b"\r\n") + b"\r\n" + json.dumps(["OBJ", "pic2", "p.svg", 300, -300, 80, 40, 0, 0, u, 0]).encode()
            w.writestr(m, b)
    z = zipfile.ZipFile(next(Q.glob("pcbnew/plugins/easyedapro/*LS2K*.epro2")))
    with zipfile.ZipFile(out / f"{name}_v3.epro2", "w") as w:
        for m in z.namelist():
            b = z.read(m)
            if m.endswith(".epru"):
                lines, done = [], set()
                for l in b.decode().split("\n"):
                    lines.append(l)
                    for kind in ("SYMBOL", "SCH_PAGE"):
                        if '"DOCHEAD"' in l and f'"{kind}"' in l and kind not in done:
                            done.add(kind)
                            lines.append(json.dumps({"type": "OBJ", "ticket": 900000, "id": "pic1"}) + "||" + json.dumps({"startX": 100.7, "startY": -113.4, "width": 80, "height": 40, "rotation": 0, "isMirror": False, "content": u}) + "|")
                b = "\n".join(lines).encode()
            w.writestr(m, b)


def main():
    seed, n = int(os.environ.get("SEED", 1)), int(os.environ.get("N", 20))
    with tempfile.TemporaryDirectory() as folder:
        out = Path(os.environ.get("KEEP", folder))
        out.mkdir(parents=True, exist_ok=True)
        for name, body in DRAWINGS.items(): write(out, name, HEAD + body + "</svg>")
        for s in range(seed, seed + n): write(out, f"r{s}", HEAD + made(random.Random(s)) + "</svg>")
        # A module of its own there: how a folder is compared is set in it.
        sys.argv[2:] = [str(f) for f in sorted(out.iterdir()) if f.suffix in (".json", ".epro", ".epro2")] + ["--format", "auto"]
        return cases.diff.main()


if __name__ == "__main__":
    sys.exit(main())
