#!/usr/bin/env python3
"""pcb import of Easy-PC and DesignSpark boards against KiCad: test/parity/easypc_pcb_import.py BLOOD_CLI KICAD_CLI

KiCad has no such board among its test files, so these are written at random the way its reader takes them, see sch_easypc_cases.py.
N is the number of boards (60), SEED which, ONLY a pattern of names, P how many run at once; KEEP leaves the files.
CHANGED is how many with some bytes changed or cut off come after them (0), and ODD how many with names and pads that are hard to read (0).
PROJECT=1 makes a project of each board and compares the project files: net classes, which nets are in them, and the board's rules.
"""
import atexit, json, os, random, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor

sys.dont_write_bytecode = True
import sch_easypc_cases as cases
from sch_easypc_cases import BIG, O, words

HERE = os.path.dirname(os.path.abspath(__file__))
cases.LISTS.update("CAreaArray CBoardArray CPadStyleExceptionList CLayerTypeList CLayerSpanArray CGroupList CCopperTerminalArray".split())
cases.SHAPES.add("CDesignCutout")
KINDS = [1, 2, 4, 8, 16, 32]
OLD_SPACES = 20


def plain_memory():
    """The environment in which KiCad lists the nets of its classes in the order of the file, and not by what memory they got."""
    made = tempfile.mkdtemp(prefix="plain-memory-", dir=os.environ.get("BP_TMP"))
    subprocess.run([os.environ.get("CC", "cc"), "-O1", "-fno-builtin", "-shared", "-fPIC", HERE + "/plain_memory.c", "-o", made + "/plain.so"], check=True)
    atexit.register(shutil.rmtree, made)
    return dict(os.environ, LD_PRELOAD=made + "/plain.so")


class Archive(cases.Archive):
    w_CDesignCutout = cases.Archive.w_shape

    def inside(self, kind, owned=True):
        if kind != "CDesignParameters": return super().inside(kind, owned)
        v = self.version
        self.obj(None)
        self.i32(1); self.junk(4)
        if v > 8999:
            self.text("w"); self.count(len(self.settings))
            for n in self.settings: self.i32(n)
        self.rows(v, [(13000, BIG, "1"), (14000, BIG, "s"), (0x36b2, BIG, "s"), (17000, BIG, "s")])
        if v > 17999: self.skip(cases.THERMAL)
        if v >= 22000: self.junk(4)

    def w_CPadStyle(self, o):
        v = self.itm(o)
        shape, drill, long, plated, third, hole, deep, corner = o.nums
        self.text(o.name); self.i32(o.size); self.i32(shape); self.i32(drill); self.i32(long); self.obj(o.own)
        if v > 8999: self.flag(plated); self.i32(third)
        if v > 12000: self.i32(hole); self.i32(deep); self.i32(corner); self.u8(1 if o.turned else 0)
        self.junk(4 * (v > 17999) + 4 * (v > 23999))

    def w_CPadStyleException(self, o):
        self.itm(o); self.obj(o.layer)
        for n in o.nums[:3]: self.i32(n)
        v = self.fmt(o)
        if v > 10000: self.i32(o.nums[3])
        self.junk(4 * (v > 17999) + 4 * (v > 23999))

    def w_CLayerType(self, o):
        v = self.itm(o)
        self.text(o.name); self.i32(o.usage)
        for b in o.shows[:4]: self.flag(b)
        if v > 8999: self.i32(o.over); self.i32(o.how)
        if v >= 0x2ee6: self.u8(1 if o.shows[4] else 0)
        self.rows(v, [(13000, BIG, "b"), (21000, BIG, "b i"), (0x6d63, BIG, "13")])

    def w_CLayer(self, o):
        v = self.itm(o)
        self.text(o.name); self.i32(o.side)
        if v < 3000: self.text(o.type.name if o.type else "")
        else: self.obj(o.type)
        self.i32(o.usage); self.flag(1)
        if v > 17999: self.u32(2); self.junk(20)
        else: self.junk(40)
        self.obj(o.net)
        if v > 17999: self.skip("b3 i b o")
        else:
            self.rows(v, [(0x7d3, BIG, "i"), (5000, BIG, "b"), (7000, 0x2711, "b"), (8000, 0x2711, "i"), (0x2712, BIG, "b2 i"), (9000, BIG, "i"), (0x2716, BIG, "i"), (9000, BIG, "i"),
                (13000, BIG, "i2"), (14000, BIG, "b")])
            if v > 0x3a99: self.skip("o")
        if o.kind == "CLayerSpan": self.obj(None); self.obj(None)

    w_CLayerSpan = w_CLayer

    def w_CNetClass(self, o):
        self.itm(o); self.text(o.name); self.junk(4); self.obj(o.one); self.obj(o.two); self.obj(o.via)
        v = self.fmt(o)
        if v > 0x32c9: self.junk(14)
        if v > 17999: self.skip(cases.THERMAL); self.junk(9)
        if v > 24999: self.i32(o.tented); self.junk(1); self.i32(o.gap); self.junk(5)
        if v > 26999: self.junk(10)

    def w_CSpacings(self, o):
        v = self.itm(o)
        if v < 0x3a98:
            for n in o.old[:OLD_SPACES + (v > 0x1f42)]: self.i32(n)
        else:
            self.u8(1 if o.both else 0); self.count(len(o.pairs))
            for k, n in o.pairs: self.i32(k); self.i32(n)
        if o.kind == "CDesignSpacings" and v > 15000: self.obj(None)

    w_CDesignSpacings = w_CSpacings

    def w_CVia(self, o):
        self.connect(o, self.itm(o))
        v = self.fmt(o)
        if v > 8999:
            self.flag(0)
            if v > 10000: self.obj(None)
            if v > 17000: self.junk(1)
            if v >= 25000: self.u8(1 if o.tented else 0)

    def w_CCopperTerminal(self, o): self.connect(o, self.itm(o))

    def w_CArea(self, o):
        self.shape_item(o, self.itm(o)); self.obj(o.layer)
        v = self.fmt(o)
        if 4000 <= v < 8000: self.text("area"); self.i32(o.use)
        elif v >= 8000:
            self.i32(o.use); self.obj(o.net); self.obj(o.copper)
            if v > 11000: self.i32(o.flags)
            if v > 8999:
                self.junk(5 if v >= 12008 else 4)
                if v > 12999: self.text(o.name)
        if v > 17999: self.skip(cases.THERMAL)
        if v > 26000: self.junk(1)

    def w_CBoard(self, o):
        self.shape_item(o, self.itm(o))
        v = self.fmt(o)
        if v > 5999: self.flag(0)
        if v > 11000: self.junk(4)

    def w_CNet(self, o):
        self.itm(o); self.text(o.name); self.obj(o.wires); self.obj(o.nodes); self.obj(o.type); self.flag(0); self.i32(o.guard or 0)
        v = self.fmt(o)
        if v > 5999: self.flag(0); self.junk(4)
        if 8999 < v < 15003: self.flag(0)
        elif v > 8999: self.junk(4)

    def w_CGroup(self, o):
        v = self.itm(o)
        if v <= 10999:
            self.obj(None)
            if self.version <= 0x839: self.count(len(o.items))
            for x in o.items: self.obj(x)
            if self.version > 0x839: self.u16(0)
            return
        self.text(o.name); self.junk(1 if v < 11003 else 4)
        for x in o.items: self.obj(x)
        self.u16(0)
        if v > 28999: self.u16(0); self.u16(0)

    def design(self, d, v):
        self.settings = d["settings"]
        self.u32(0); self.i32(v)
        self.version, self.wide = v, not v > 7999
        if v >= 0x1f44: self.i32(self.product)
        self.skip("i4 b i" if v < 0x834 else "i4")
        self.obj(d["areas"]); self.obj(d["boards"]); self.obj(d["coppers"])
        if v > 2999: self.skip("o")
        self.obj(d["layers"])
        if v > 0x2713: self.skip("o")
        self.obj(d["classes"]); self.obj(d["symbols"]); self.obj(d["nets"]); self.obj(d["pads"]); self.skip("o")
        self.obj(d["texts"]); self.skip("o"); self.obj(d["spacings"]); self.skip("o3"); self.obj(d["parts"]); self.skip("o")
        self.obj(d["defaults"]); self.skip("o3"); self.obj(None); self.skip("o"); self.skip("i3 o2" if v < 0x835 else "i o2")
        self.i32(d["isolation"])
        if v > 3999: self.junk(8)
        self.i32(d["relief"])
        if v > 15000: self.junk(4)
        if v > 0x3e81: self.u8(1 if d["slanted"] else 0)
        self.junk(4)
        if v > 0x7d5: self.skip("b i2")
        if v > 0x835: self.obj(d["groups"])
        if v > 2999: self.skip("s b o"); self.flag(0)
        if v >= 0x2713: self.skip("o")
        self.rows(v, [(12000, BIG, "o"), (16000, BIG, "o2"), (17000, BIG, "o"), (22000, BIG, "o"), (0x6d62, BIG, "s"), (29001, BIG, "o"), (30000, BIG, "o"), (0x7531, BIG, "o"), (0x36b1, BIG, "o")])
        if v < 0x36b1: self.grid("CScreenGrid"); self.inside("COldWorkingGrid")
        self.inside("CDesignColours"); self.grid("CDesignView")
        if v > 0x833: self.inside("CUnits")
        if v > 0x834: self.inside("CRoutingParameters")
        if v > 2999: self.inside("CPlacementParameters")
        if v > 7999: self.skip("o2")
        if v > 8000: self.inside("CDesignParameters")
        if v >= 9000: self.junk(8); self.inside("CUnits")
        if v > 9999: self.inside("CManufactureData")
        if v >= 13000: self.inside("CCheckParameters"); self.inside("CCheckParameters"); self.skip("o2")
        if v > 22999: self.grid("CComponentRules")
        if v > 23999: self.grid("CComponentColours")
        return bytes(self.out)


class Draw(cases.Draw):
    def __init__(self, r, v, own, product):
        super().__init__(r, v, own, product)
        self.own_old = r.random() < .15
        self.lines = [O("CLineStyle", size=s) for s in (0, 1000, 2540, 5001)]
        self.tracks = [O("CTrackStyle", size=s) for s in (1500, 2540, 10000)] + [None]
        self.layers, self.copper_layers, self.other = [], [], []
        def kind(name, usage): return O("CLayerType", name=name, usage=usage, shows=[r.random() < .6 for _ in range(5)], over=r.choice([0, 1000, -500, 20]), how=r.choice([0, 1, 2]))
        def layer(name, side, usage, type=None): o = O("CLayer", name=name, side=side, usage=usage, type=type); self.layers.append(o); return o
        electric = r.choice([None, kind("Electrical", 2)])
        self.all, self.front, self.back = layer("[Through Hole]", 3, 1), layer("[Top]", 0, 1), layer("[Bottom]", 1, 1)
        self.copper_layers.append(layer("Top Copper", 0, 2, electric))
        self.inner = [layer(r.choice(["Inner %d" % k, "Power Plane %d" % k, "Same"]), 2, 2, electric) for k in range(r.choice([0, 0, 1, 2, 2, 3, 5]))]
        self.copper_layers += self.inner + [layer("Bottom Copper", 1, 2, electric)]
        for name in ("Silkscreen", "Solder Resist", "Paste Mask", "Solder mask", "Documentation", "Assembly \"x\"", ""):
            if r.random() < .25: continue
            t = kind(name, 4)
            for side, what in ((0, "Top "), (1, "Bottom ")):
                if r.random() < .85: self.other.append(layer(what + name, side, 4, t))
        if r.random() < .5: self.other.append(layer("Notes", r.choice([0, 2, 3]), 4, None))
        if r.random() < .2: r.shuffle(self.layers)
        self.pads = [self.pad_style(k) for k in range(r.randint(2, 7))]

    def pad_style(self, k):
        r = self.r
        size, drill = r.choice([10000, 15000, 17780, 25401, 6000]), r.choice([0, 0, 8000, 9000, 6001, 20000])
        shape = r.choice([0, 0, 1, 2, 3, 4, 7, 9])
        o = O("CPadStyle", name="Style %d" % k, size=size if r.random() < .95 else 0, nums=[shape, drill, r.choice([0, 0, 20000, 30001, 12000]), r.random() < .8, r.choice([0, 1000, 2500, 9000]), r.choice([0, 0, 0, 3]), r.choice([12000, 22000]), 0])
        if o.nums[0] in (7, 9): o.size = size
        if o.nums[1] and r.random() < .02: o.nums[5], o.turned = 3, True
        if r.random() < .3:
            at = r.sample(self.layers, min(len(self.layers), r.randint(1, 3)))
            o.own = words("CPadStyleExceptionList", o, [O("CPadStyleException", o, layer=l, nums=[r.choice([0, 1, 2, 3, 4, 7, 9]), r.choice([0, 8000, 12000, 22000]), r.choice([0, 15000, 30000]), r.choice([0, 1500])]) for l in at])
        return o

    def any_layer(self): return self.r.choice(self.copper_layers + self.other * 2 + [self.r.choice(self.layers)])
    def where(self, s): return dict(super().where(s), layer=self.any_layer() if self.r.random() < .97 else None)

    def ring(self, owner, x, y, w, h, kind="CDesignShape", holes=True):
        r = self.r
        o = O(kind, owner, old_schema=self.own_old, closed=True)
        how = r.random()
        if how < .15: spots = [(x, y + h // 2, 180000), (x + w, y + h // 2, 180000)]
        elif how < .4: q = min(w, h) // 5; spots = [(x + q, y, 0), (x + w - q, y, 90000), (x + w, y + q, 0), (x + w, y + h, 0), (x, y + h, 0), (x, y + q, 90000)]
        elif how < .5: spots = [(x, y, 45000), (x + w, y, 0), (x + w, y + h, 33333), (x, y + h, 1)]
        else: spots = [(x, y, 0), (x + w, y, 0), (x + w, y + h, 0), (x, y + h, 0)]
        turn = r.random() < .3 and how >= .5
        if turn: spots.reverse()
        o.points = [O("CShapeSegment", shape=o, x=a, y=b, left=True, angle=c) for a, b, c in spots]
        if holes and r.random() < .3: o.cutouts = [self.ring(owner, x + w // 3, y + h // 3, w // 6, h // 6, "CDesignCutout", False)]
        return o

    def drawing(self, kind, spread, **k):
        o = O(kind, style=self.r.choice(self.lines + [None]), filled=self.r.random() < .4, **k)
        if self.r.random() < .4: o.shape = self.shape(o, spread)
        else: o.shape = self.ring(o, self.n(0, spread), self.n(0, spread), self.r.choice([50800, 127000, 250000]), self.r.choice([50800, 127000, 77777]))
        return o

    def copper(self, owner, spread):
        o = super().copper(owner, spread)
        o.layer = self.any_layer()
        return o

    def design(self, tag):
        r = self.r
        symbols, comps, pads = [], [], []
        for k in range(r.randint(1, 3)):
            n = r.choice([1, 2, 3, 6, 8])
            s = self.symbol(r.choice(["SOT%d" % k, "A:B/<%d>" % k, "DIP"]), n)
            s.origin.layer = r.choice([None, self.any_layer()])
            for p in s.pads.items:
                p.style = r.choice(self.pads)
                p.layer = r.choice([None, self.all, self.all, self.front, self.back, self.copper_layers[0]])
                if r.random() < .05: p.number = r.randint(0, 9)
            count = r.choice([1, 1, 2]) if n > 1 else 1
            cut = n // count
            gates = [O("CSymbol", name="G", pads=O("CFreePadArray", items=[None] * m)) for m in ([n] if count == 1 else [cut, n - cut])]
            part = self.part(r.choice(["RES", "PART %d" % k]), count, gates, r.random() < .9)
            symbols.append((s, part))
        for k in range(r.randint(0, 6)):
            s, part = r.choice(symbols)
            c = O("CComponentInstance", part=part, name=r.choice(["R%d", "U%d", "IC %d", "__%d"]) % (k + 1), types=3, suppress=0)
            c.attrs = self.attributes(c)
            i = O("CSymbolInstance", c, symbol=s, gate=-1 if r.random() < .97 else 0, angle=r.choice([0, 90000, 180000, 270000, 45000, 30001]), mirrored=r.random() < .4, placed=r.random() < .97, x=self.n(5, 75), y=self.n(5, 55))
            i.places = words("CValuePositionArray", i, [self.values(i, 80, [1, 1, 2, 3, 0x10, 0x8001]) for _ in range(r.randint(0, 4))])
            i.old_name = r.choice([None, O("CSymbolName", i, **self.where(80))])
            mine = []
            for p in s.pads.items:
                q = O("CPadInstance", i, pad=p, own=r.choice(self.pads) if r.random() < .1 else None)
                q.at = self.place(i, s, p.x, p.y)
                mine.append(q); pads.append(q)
            i.pads = words("CPadInstanceArray", i, mine)
            c.symbols = words("CSymbolInstanceArray", c, [i])
            comps.append(c)
        free = [O("CFreePad", layer=r.choice([None, self.all, self.front, self.back]), number=r.choice([0, 0, 1, 7]), angle=self.turn(), style=r.choice(self.pads + [None]), x=self.n(5, 75), y=self.n(5, 55)) for _ in range(r.randint(0, 3))]
        for p in free: p.at = (p.x, p.y)
        coppers = [self.copper(None, 80) for _ in range(r.randint(0, 6))]
        ends = []
        for c in coppers:
            if r.random() < .5:
                t = O("CCopperTerminal", c, x=self.n(0, 80), y=self.n(0, 60))
                t.at = (t.x, t.y)
                c.ends = words("CCopperTerminalArray", c, [t]); ends.append(t)
        classes = [O("CNetClass", name=n, one=r.choice(self.tracks), two=r.choice(self.tracks), via=r.choice(self.pads), tented=r.choice([0, 1, 2]), gap=2000) for n in r.sample(["Signal", "Power", "Default", "It's", "a\\"], r.randint(0, 3))]
        nets = self.wired(pads + free + ends, classes)
        for l in self.inner:
            if nets and r.random() < .5: l.net = r.choice(nets)
        areas = []
        for k in range(r.choice([0, 0, 1, 2, 4])):
            a = self.drawing("CArea", 60, layer=self.any_layer(), use=r.choice([0, 1, 1, 1, 2]), flags=r.choice([0, 0, 0, 1, 0x100, 0x120]), net=r.choice(nets + [None]), name=r.choice(["", "", "Zone A", "é"]))
            if a.use == 1: a.layer = r.choice(self.copper_layers)
            if a.flags & 0x100: a.layer = r.choice(self.copper_layers + [self.all, self.front, None])
            if a.use == 1 and r.random() < .6:
                inside = [self.copper(None, 60) for _ in range(r.randint(1, 2))]
                for c in inside: c.layer, c.filled = a.layer, True
                a.copper = words("CFreeCopperArray", a, inside)
                if r.random() < .5: coppers += inside
            areas.append(a)
        boards = []
        for k in range(r.choice([0, 1, 1, 1, 1, 1, 2])):
            b = O("CBoard", style=r.choice(self.lines + [None]), filled=False)
            b.shape = self.ring(b, -12700 + 1100000 * k, -12700, 1040000, 810000)
            boards.append(b)
        texts = [O("CFreeText", text=r.choice(cases.TEXTS), **self.where(70)) for _ in range(r.randint(0, 5))]
        everything = coppers + texts + free + areas + comps + [c for n in nets for c in n.wires.items] + [n.what for x in nets for n in x.nodes.items if n.what.kind == "CVia"]
        groups = [O("CGroup", name=r.choice(["", "Group", "G 2"]), items=r.sample(everything, min(len(everything), r.randint(0, 5)))) for _ in range(r.choice([0, 0, 1, 2]))]
        spaces = O(r.choice(["CSpacings", "CDesignSpacings"]), both=r.random() < .5, old=[r.choice([2540, 1500, 0, 3001]) for _ in range(21)], pairs=[(a << 16 | b, r.choice([2540, 1500, 0, 3001, 12345])) for a in KINDS for b in KINDS if r.random() < .6])
        arr = lambda kind, items: words(kind, None, items) if items or r.random() < .7 else None
        return dict(areas=arr("CAreaArray", areas), boards=arr("CBoardArray", boards), coppers=arr("CFreeCopperArray", coppers), layers=words("CLayerArray", None, self.layers), classes=arr("CNetClassArray", classes),
            symbols=words("CSymbolArray", None, [s for s, _ in symbols]), nets=arr("CNetArray", nets), pads=arr("CFreePadArray", free), texts=arr("CFreeTextArray", texts), spacings=spaces if r.random() < .8 else None,
            parts=arr("CComponentInstanceArray", comps), defaults=r.choice([None, O("CDefaults", style=r.choice(self.styles))]), isolation=r.choice([2540, 3000, 5001]), relief=r.choice([2540, 4001, 2000]), slanted=r.random() < .5,
            groups=arr("CGroupList", groups), settings=[r.choice([0, 0, 1000, 2540, 5001]) for _ in range(r.choice([0, 5, 39, 45]))])

    def wired(self, pads, classes):
        r = self.r
        pads = pads[:]
        r.shuffle(pads)
        nets = []
        for k in range(r.randint(0, 5)):
            net = O("CNet", name=r.choice(cases.NAMES + ["N%d" % (k + 10)] * 4), type=r.choice(classes + [None]), guard=r.choice([0, 0, 500]))
            nodes = []
            for _ in range(r.randint(0, 5)):
                if not pads: break
                q = pads.pop()
                q.node = O("CNode", net, what=q, x=q.at[0], y=q.at[1])
                nodes.append(q.node)
            for _ in range(r.randint(0, 3)):
                n = O("CNode", net, x=self.n(5, 75), y=self.n(5, 55))
                n.what = O("CVia", net, x=n.x, y=n.y, style=r.choice(self.pads), node=n, tented=r.random() < .4)
                nodes.append(n)
            wires = []
            for a, b in zip(nodes, nodes[1:]):
                c = O("CConnection", net, a=a, b=b)
                if r.random() < .9:
                    t = c.track = O("CTrack", c, old_schema=self.own_old, closed=False, layer=r.choice(self.copper_layers) if r.random() < .97 else None)
                    pts = [(a.x, a.y), (b.x, a.y), (b.x, b.y)] if r.random() < .8 else [(a.x, a.y), (b.x, b.y)]
                    t.points = [O("CTrackSegment", shape=t, x=x, y=y, left=r.random() < .5, angle=r.choice([0, 0, 0, 90000, 45000, 180000, 1, 250000]), style=r.choice(self.tracks)) for x, y in pts]
                wires.append(c)
            net.wires, net.nodes = words("CConnectionArray", net, wires), words("CNodeArray", net, nodes)
            nets.append(net)
        return nets


def odd_board(r, d, design):
    """Names KiCad reads in its own way, and pads and holes without a size or with one below nothing."""
    if r.random() < .6: cases.odd_words(r, design)
    if r.random() < .6:
        for p in d.pads:
            if r.random() < .5: p.size = r.choice([0, 0, -5000, 15000])
            if r.random() < .5: p.nums[0] = r.choice([0, 1, 2, 3, 4, 7, 9])
            if r.random() < .3: p.nums[2] = r.choice([0, -7000, 20000])
            if r.random() < .3: p.nums[4] = r.choice([0, -3, 1000, 90000])


def board(r, tag, hurt=False, odd=False):
    v = r.choice(cases.VERSIONS)
    own = v if r.random() < .8 else r.choice([x for x in cases.VERSIONS if (x > 7999) == (v > 7999)])
    d = Draw(r, v, own, r.choice([1, 1, 0x943e3, 0xcf153, 0xe002e, 0x311f3]))
    streams = {"\x05FileType": b"PCB Design\nmore", "Contents": None}
    design = d.design(tag)
    if design["defaults"]: design["defaults"].usual = random.Random(f"usual {tag}").choice(["Signal", "power", "DEFAULT", "", "None", None])
    if odd: odd_board(r, d, design)
    streams["Contents"] = Archive(r, d.product).design(design, v)
    if r.random() < .5: streams["\x05SummaryInformation"] = cases.summary(r)
    names = [l.name for l in d.layers if isinstance(l.name, str)]
    chosen = {n: r.choice(["F.Cu", "B.Cu", "In1.Cu", "In3.Cu", "F.SilkS", "B.Mask", "User.3", "Cmts.User", "Nowhere"]) for n in r.sample(names, min(len(names), r.randint(0, 5)))}
    if r.random() < .3: chosen["Not there"] = "F.Cu"
    return cases.damaged_file(r, streams) if hurt else cases.compound(streams), chosen if r.random() < .3 else None


def projects(blood, kicad, files):
    """Whether both make the same project file of every board."""
    memory = plain_memory()
    def made(cli, tag, path):
        out = f"{path}.{tag}"
        os.makedirs(out)
        subprocess.run([cli, "import", "-o", out + "/e.kicad_pro", path], capture_output=True, env=memory if cli == kicad else None)
        if not os.path.exists(out + "/e.kicad_pro"): return None
        whole = json.load(open(out + "/e.kicad_pro"))
        whole["boards"] = [name for _, name in whole.get("boards", [])]  # the other word is a new id
        return whole
    def told(a, b, at=""):
        if isinstance(a, dict) and isinstance(b, dict): return [x for k in sorted({*a, *b}) for x in told(a.get(k), b.get(k), f"{at}.{k}")]
        return [] if a == b else [f"  {at}\n    KiCad {json.dumps(a)[:600]}\n    ours  {json.dumps(b)[:600]}"]
    def one(path):
        theirs, ours = made(kicad, "kicad", path), made(blood, "ours", path)
        rows = told(theirs, ours)
        if rows: print(os.path.basename(path), *rows, sep="\n", flush=True)
        return not rows, theirs is None
    with ThreadPoolExecutor(int(os.environ.get("P", "8"))) as pool: seen = list(pool.map(one, files))
    print(f"{sum(s for s, _ in seen)} of {len(seen)} project files are the same, {sum(n for _, n in seen)} boards KiCad makes none of")
    return int(not all(s for s, _ in seen))


def main():
    sys.setrecursionlimit(100000)
    folder = f"{os.environ.get('BP_TMP', '/tmp')}/easypc-{os.getpid()}/"
    os.makedirs(folder)
    seed, files = int(os.environ.get("SEED", "1")), []
    sound = int(os.environ.get("N", "60"))
    changed = int(os.environ.get("CHANGED", "0"))
    for k in range(sound + changed + int(os.environ.get("ODD", "0"))):
        name = f"{'b' if k < sound else 'c' if k < sound + changed else 'o'}{seed}_{k}"
        if not re.search(os.environ.get("ONLY", ""), name): continue
        data, chosen = board(random.Random(f"{seed}/{k}"), k, sound <= k < sound + changed, k >= sound + changed)
        files.append(folder + name + ".pcb")
        open(files[-1], "wb").write(data)
        if chosen is not None: json.dump(chosen, open(files[-1] + ".map", "w"))
    if not files: sys.exit("nothing to compare")
    if "PROJECT" in os.environ: bad = projects(*sys.argv[1:3], files)
    else: bad = subprocess.run([sys.executable, HERE + "/pads_import.py", *sys.argv[1:3], *files], env=dict(os.environ, ONLY="")).returncode
    if not bad and "KEEP" not in os.environ: shutil.rmtree(folder)
    sys.exit(bad)


if __name__ == "__main__": main()
