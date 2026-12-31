#!/usr/bin/env python3
"""`sch import` of OrCAD Capture designs, ours against KiCad's, on designs put together from the one in KiCad's tests.

    sch_orcad_designs.py path/to/kicad_cli CLAYR6.DSN

Where sch_orcad_cases.py changes bytes where they lie, this adds what that design does not have: off-page connectors,
ports, buses, more pages, folders that nothing links to, blocks with pages below them, pictures (of every kind with KINDS=1), references with a #,
part variants, and (`harm`) streams that cannot be read in full. SEED, N, ONLY, KEEP and SHOW as there. An exit of 254 counts as left to KiCad.
"""
import concurrent.futures, os, random, re, struct, subprocess, sys, tempfile
from collections import Counter
from pathlib import Path

from orcad_design import LONG, MARK, Occurrences, Page, block, block_spots, body_at, cache_data, cache_items, compound, empty_scope, record, rename_pin, stops, streams, word
from sch_orcad_cases import KICAD, compare, run

ROOT = ("Views", "SCHEMATIC1")
PICTURES = {}


def other_pictures():
    """With KINDS=1: one picture of every kind that KiCad reads, and some that it does not read."""
    keep, sys.argv = sys.argv, [sys.argv[0], KICAD]
    os.environ.setdefault("KICAD_CLI", KICAD)
    sys.path.insert(0, str(Path(__file__).parent))
    import pictures_diff
    sys.argv = keep
    every = pictures_diff.pictures()
    for n in ("gif", "gif-clear", "tiff-tiff_lzw", "pcx", "ppm", "tga-24", "xpm", "ico", "cur", "bmp-24"):
        PICTURES[n] = every[n]
    PICTURES.update({"cut-bmp": every["bmp-24"][:70], "cut-gif": every["gif"][:20], "words": b"no picture at all"})


class Strings:
    """The library's table of words, which can grow."""
    def __init__(self, b):
        u16 = lambda at: struct.unpack_from("<H", b, at)[0]
        q = 52 - 4
        n = u16(q)
        q += 2 + 60 * max(n - 1, 0)
        q += 2 + 2 * u16(q) + 8
        for _ in range(8):
            q += u16(q) + 3
        q += 156
        n, self.at = struct.unpack_from("<I", b, q)[0], q
        q += 4
        self.words = []
        for _ in range(n):
            self.words.append(b[q + 2:q + 2 + u16(q)])
            q += u16(q) + 3
        self.head, self.tail = b[:self.at], b[q:]

    def of(self, w):
        if w not in self.words:
            self.words.append(w)
        return self.words.index(w)

    def data(self): return self.head + struct.pack("<I", len(self.words)) + b"".join(word(w) for w in self.words) + self.tail


def wire(r):
    """(object, net, colour, x1, y1, x2, y2) and where they lie."""
    a = body_at(r, 0)[0]
    return struct.unpack_from("<7i", r, a), a


def connector(kind, strings, name, look, x, y, number, shown, colour=48):
    """An off-page connector (38) or a port (23) with its corner at x, y."""
    body = struct.pack("<2I", strings.of(name), 0) + word(look) + struct.pack("<I6h2B2x", number, y, x, y + 10, x + 40, x, y, colour, 0)
    if shown:
        body += struct.pack("<H", 1) + record(39, struct.pack("<I2hHBHB", strings.of(b"Name"), 5, -8, shown[0] << 14 | shown[1], 48, 0x100, 0))
    else:
        body += struct.pack("<H", 0)
    return record(kind, body + b"\0") + (bytes([kind + 0]) + struct.pack("<I", number + 1) if kind == 38 else b"")


def names(page):
    out = {}
    for n, i in page.nets:
        out.setdefault(i, []).append(n)
    return out


def join(page, strings, rng, kind, done):
    """Connectors at ends of wires, mostly with the name of their net."""
    known, ends = names(page), []
    for r in page.wires:
        q, _ = wire(r)
        if q[1] in known:
            ends += [(q[3], q[4], known[q[1]]), (q[5], q[6], known[q[1]])]
    for k in range(rng.randint(1, 4)):
        x, y, called = rng.choice(ends)
        name = rng.choice(called) if rng.random() < .75 else rng.choice([b"FAR_1", b"far_1", b"VCC", b"SDA"])
        if rng.random() < .5:
            page.nets = [(name if n in called and i in known and known[i] == called else n, i) for n, i in page.nets]
        look = rng.choice([b"OFFPAGELEFT-L", b"OFFPAGERIGHT-R"] if kind == 38 else [b"PORTLEFT-L", b"PORTRIGHT-R", b"PORTBOTH-L", b"PORTNO"])
        shown = rng.choice([None, (0, 0), (1, 0)])
        off = rng.choice([0, 0, 0, 5])
        (page.offpage if kind == 38 else page.ports).append(connector(kind, strings, name, look, x + off, y, 900000 + 10 * k + rng.randint(1, 3), shown))
        done.append(f"{look.decode()} {name.decode('cp1252')} {x + off},{y}")


def drawn_wire(number, net, x1, y1, x2, y2, bus=False, alias=None):
    """A wire (20) or bus (21), which may have its name written at its start."""
    aliases = [record(49, struct.pack("<5I", x1, y1, 48, 0, 0) + word(alias))] if alias else []
    return record(21 if bus else 20, struct.pack("<7i", number, net, 48, x1, y1, x2, y2) + b"\0" + struct.pack("<H", len(aliases)) + b"".join(aliases) + struct.pack("<H2I", 0, 3, 5))


def group(net, members=None):
    """The row of a net (0x34), or of a bus with its lines (0x35)."""
    body = struct.pack("<I", net) + word(b"") + struct.pack("<4I", 0, 48, 5, 3)
    if members is not None:
        body += struct.pack("<H", len(members)) + struct.pack(f"<{len(members)}I", *members)
    return struct.pack("<BII", 0x34 if members is None else 0x35, len(body), 0) + body


RANGE = re.compile(rb"(\w+)\[(\d+)(\.\.|:|-)(\d+)\]")


def buses(page, strings, rng, done, given=()):
    """Buses beside the drawing, whose lines leave them by entries or as plain wires. Those `given` have a port."""
    ids = {n: i for n, i in page.nets}
    for k in range(len(given) or rng.randint(1, 3)):
        base, first, last = rng.choice([(b"GPIO", 4, 1), (b"GPIO", 1, 9), (b"LED", 1, 2), (b"D", 3, 0), (b"D", 0, 3), (b"AD", 7, 4)])
        name = base + b"[%d%s%d]" % (first, rng.choice([b"..", b"..", b"..", b":", b"-"]), last)
        if given:
            name = given[k]
            m = RANGE.fullmatch(name)
            base, first, last = m[1], int(m[2]), int(m[4])
        lines = [base + b"%d" % i for i in range(min(first, last), max(first, last) + 1)]
        for n in [name, *lines]:
            if n not in ids:
                ids[n] = 700000 + 100 * k + len(ids)
                page.nets.append((n, ids[n]))
                if n != name:
                    page.groups[0].append(group(ids[n]))
        x, y, high = 1900 + 200 * k, 200 + 10 * rng.randint(0, 5), 30 * len(lines) + 40
        page.wires.append(drawn_wire(800000 + 1000 * k, ids[name], x, y, x, y + high, True, name if rng.random() < .8 else None))
        if rng.random() < .4:
            page.wires.append(drawn_wire(800001 + 1000 * k, ids[name], x, y + high, x + 100, y + high, True))
        shown = [n for n in lines if rng.random() < .85]
        for j, n in enumerate(shown):
            at, entry = y + 20 + 30 * j, rng.random() < .7
            side = rng.choice([1, 1, -1])
            if entry:
                page.entries.append(record(29, struct.pack("<I4i8x", 48, x, at, x + 10 * side, at + 10)))
            here = (x + 10 * side, at + 10) if entry else (x, at)
            page.wires.append(drawn_wire(800010 + 1000 * k + j, ids[n], *here, x + 60 * side, here[1], alias=n if rng.random() < .8 else None))
        if rng.random() < .7:
            page.groups[1].append(group(ids[name], [ids[n] for n in lines]))
        if rng.random() < (.85 if given else .3):
            port = rng.random() < (.85 if given else .5)
            (page.ports if port else page.offpage).append(connector(23 if port else 38, strings, name, b"PORTLEFT-L" if port else b"OFFPAGELEFT-L", x, y, 910000 + 10 * k, None))
        done.append(f"bus {name.decode()} {len(shown)}")


def bus_pins(page, rng, done):
    """Pins of blocks that take a bus, which often goes by another name outside."""
    ids = {n: i for n, i in page.nets}
    drawn = [i for i, r in enumerate(page.parts) if r[0] == 12]
    for k, i in enumerate(rng.sample(drawn, rng.randint(1, 4))):
        r, spots = page.parts[i], block_spots(page.parts[i])
        n = rng.randrange(len(block(r)[2]))
        inner, outer = rng.choice([(b"D[3..0]", b"DATA[7..4]"), (b"D[0..3]", b"D[0..3]"), (b"AD[1..2]", b"LED[1..2]"), (b"GPIO[4..1]", b"GPIO[4..1]"), (b"X[0..3]", b"GPIO[1..4]"), (b"D[3..0]", b"AD[0..3]"), (b"A[0..1]", b"B[0..3]")])
        if n not in spots or RANGE.fullmatch(block(r)[2][n]):
            continue
        page.parts[i] = rename_pin(r, n, inner)
        x, y = spots[n]
        for name in (outer,):
            if name not in ids:
                ids[name] = 760000 + k
                page.nets.append((name, ids[name]))
        kept, made = [], 0
        for w in page.wires:
            q, _ = wire(w)
            if (x, y) in ((q[3], q[4]), (q[5], q[6])):
                w, made = drawn_wire(820000 + 10 * k + made, ids[outer], *q[3:7], True, outer if rng.random() < .7 else None), made + 1
            kept.append(w)
        page.wires = kept
        done.append(f"pin {inner.decode()} of {block(r)[1].decode()} at {outer.decode()} {made}")


SUPPLIES = [(b"VCC", 10, 0, b"8"), (b"GND", 10, 20, b"4")]


def package(tree, rng, name, letters, supplied, visible):
    """Adds a package of several units to the library. The units in `supplied` have supply pins without length."""
    lists = cache_items(tree[("Cache",)])
    row = lambda n, key: next(rows[0] for k, rows in lists[n] if k == key)
    source, stamp, look = row(1, b"LED.Normal")
    a, (end, more, pins, head, *_) = stops(look)
    body = look[a:]
    first = body_at(look, a + pins + 2)[1] - a
    after = body_at(look, a + first)[1] - a
    drawn = []
    for i, letter in enumerate(letters):
        full = name + letter + b".Normal"
        rows, n = body[pins + 2:after], 2
        if letter in supplied:
            for called, x, y, _ in SUPPLIES:
                rows += record(26, word(called) + struct.pack("<4iHHI", x, y, x, y, 0x81 if not visible else 1, 0, 7) + b"\x1a" + bytes(5))
                n += 1
        cut = 3 + struct.unpack_from("<H", body, 0)[0]
        by, wide = 2 + len(full) + 1 - cut, len(rows) - (after - pins - 2)
        new = word(full) + body[cut:pins] + struct.pack("<H", n) + rows + body[after:]
        lists[1].append((full, [(source, stamp, record(24, new, more=[more + by + wide, pins + by, head + by]))]))
        numbers = [b"%d" % (2 * i + 1 + (2 * i + 1 >= 4) + (2 * i + 2 >= 8)), b"%d" % (2 * i + 2 + (2 * i + 2 >= 4) + (2 * i + 2 >= 8))] + ([n for *_, n in SUPPLIES] if letter in supplied else [])
        drawn.append(record(32, word(letter) + word(name) + struct.pack("<H", len(numbers)) + b"".join(word(n) + b"\x7f" for n in numbers)))
    top = word(name) + word(source)
    lists[2].append((name, [(source, stamp, record(6, top + struct.pack("<H", len(letters)) + b"".join(word(name + l + b".Normal") for l in letters), more=[len(top)]))]))
    lists[3].append((name, [(source, stamp, record(31, top + word(b"U") + word(b"") + word(b"DIP8") + struct.pack("<H", len(letters)) + b"".join(drawn), more=[len(top)]))]))
    tree[("Cache",)] = cache_data(lists)


def unit(page, strings, name, letter, index, reference, x, y, number, supplies):
    """Places one unit; every supply is "name" (connected by its name only), "wire" (a wire too) or "open"."""
    ids = {n: i for n, i in page.nets}
    value = strings.of(name)
    lib = strings.of(next((w for w in strings.words if w.endswith(b"SYMLIB.OLB")), b"SYMLIB.OLB"))
    body = struct.pack("<2I", 0, lib) + word(name + letter + b".Normal") + struct.pack("<I4h2h", number, y - 5, x - 10, y + 25, x + 40, x, y) + b"\x30\0\0\0" + b"\0\0" + b"\0"
    body += word(reference) + struct.pack("<I", value) + bytes(10)
    head = len(body)
    spots = [(-10, 10, 0), (40, 10, 0)]
    for k, how in enumerate(supplies or []):
        called, px, py, _ = SUPPLIES[k]
        net = ids[called] if how != "open" else 0
        spots.append((px, py, net))
        if how == "wire":
            page.wires.append(drawn_wire(number + 10 + k, net, x + px, y + py, x + px, y + (-20 if k == 0 else 50)))
    rows = [record(16, struct.pack("<3h2I", k + 1, x + px, y + py, 0, net) + bytes(4)) for k, (px, py, net) in enumerate(spots)]
    body += struct.pack("<H", len(rows)) + b"".join(rows)
    pins = len(body)
    page.parts.append(record(13, body + word(name) + struct.pack("<H", index), more=[pins, head]))


def units(tree, page, strings, rng, done):
    """Packages of several units, whose supplies some designs only name."""
    for k in range(rng.randint(1, 2)):
        name = b"DUAL%d" % k
        letters = rng.choice([b"AB", b"AB", b"ABC"])
        letters = [letters[i:i + 1] for i in range(len(letters))]
        supplied = rng.choice([letters[:1], letters[:1], letters[-1:], letters])
        package(tree, rng, name, letters, supplied, rng.random() < .15)
        for n in range(rng.randint(1, 3)):
            reference = rng.choice([b"U%d" % (90 + 3 * k + n)] * 5 + [b"U90", b"U?"])
            some = [i for i in range(len(letters)) if rng.random() < .85]
            if rng.random() < .15:
                some.append(rng.randrange(len(letters)))
            rng.shuffle(some)
            for at, i in enumerate(some):
                how = [rng.choice(["name", "name", "wire", "open"]) for _ in SUPPLIES] if letters[i] in supplied else None
                unit(page, strings, name, letters[i], i, reference, 1750 + 80 * at, 100 + 400 * k + 110 * n, 700000 + 1000 * k + 200 * n + 20 * at, how)
                done.append(f"{reference.decode()} {name.decode()}{letters[i].decode()} {'/'.join(how or [])}")


def prefixes(tree, page, rng, done):
    """Packages whose references start with a #, or parts placed with such a reference."""
    lists = cache_items(tree[("Cache",)])
    for name, rows in lists[3]:
        if rng.random() < .5:
            continue
        for i, (source, stamp, r) in enumerate(rows):
            a, spots = stops(r)
            body, at = r[a:], spots[1]
            n = 3 + struct.unpack_from("<H", body, at)[0]
            new = rng.choice([b"#U", b"#PWR", b"#"])
            rows[i] = (source, stamp, record(31, body[:at] + word(new) + body[at + n:], more=[at]))
            done.append(f"prefix {name.decode()} {body[at + 2:at + n - 1].decode()} {new.decode()}")
    tree[("Cache",)] = cache_data(lists)
    # The table of the design has the last word on what a part is called.
    table = Occurrences(tree[ROOT + ("Hierarchy", "Hierarchy")])
    for p in table.root["parts"]:
        if re.fullmatch(rb"[A-Z]+\d+", p["ref"]) and rng.random() < .4:
            done.append(f"placed {p['ref'].decode()}")
            p["ref"] = b"#" + p["ref"]
    tree[ROOT + ("Hierarchy", "Hierarchy")] = table.data()


def said_of(r):
    """The properties of a record, as numbers in the table of words."""
    q = 9 * LONG.get(r[0], 2) + 1
    n = max(struct.unpack_from("<h", r, q)[0], 0)
    return [struct.unpack_from("<2I", r, q + 2 + 8 * i) for i in range(n)]


def variants(tree, page, strings, rng, done):
    """Part variants: who is left out, and new properties by group and by page."""
    framed = lambda b: struct.pack("<I", len(b)) + b
    listed = lambda names: framed(b"\xf9".join([b"%d" % len(names)] + names) if names else b"\xfb")
    words = lambda all: struct.pack("<I", len(all)) + b"".join(word(w) for w in all)
    parts = Occurrences(tree[ROOT + ("Hierarchy", "Hierarchy")]).root["parts"]
    called = [strings.words[n] for r in page.parts for n, _ in said_of(r)]
    if called and rng.random() < .5:
        # Some parts are not fitted in the design itself.
        n, v = rng.choice([p for r in page.parts for p in said_of(r)])
        strings.words[n], strings.words[v] = b"Installed Component", b"NI"
        done.append("some not fitted")
    if rng.random() < .5:
        # The title block names the design, which stands for the variant.
        for i, r in enumerate(page.titles):
            r, at = bytearray(r), 9 * LONG.get(r[0], 2) + 3
            for k in range(len(said_of(r))):
                if rng.random() < .5:
                    new = rng.choice([b"<Core Design>", b"A <Core Design> x <Core Design>"])
                    struct.pack_into("<I", r, at + 8 * k + 4, strings.of(new))
                    done.append(f"title {k} {new.decode()}")
            page.titles[i] = bytes(r)
    names = [b"Value", b"value", b"PCB Footprint", b"Footprint", b"Maker", b"MAKER", b"Description", b"Datasheet", b"Name", b"Reference", b"Voltage", b"\xb5F"] + called[:6]
    values = [b"10k", b"", b"UNDEFINED", b"NI", b"<Maker>", b"a~b", b"1~2", b"\xb5\xe9 {slash}", b'"q" \\', b"0603", b"x y"]
    some = lambda: {rng.choice(names): rng.choice(values) for _ in range(rng.randint(1, 4))}
    groups = rng.sample(["Common", "G1", "g1", "Alt", "Low cost"], rng.randint(1, 3))
    store, shown = ("CIS", "VariantStore"), []

    def group(path, own, on_page):
        who = rng.sample(parts, rng.randint(1, min(8, len(parts))))
        if rng.random() < .85:
            tree[path + (own,)] = framed(b"\xb0".join([b"1"] + [b"%d~%d" % (p["id"][0], rng.random() < .4) for p in who]))
        if rng.random() < .7:
            rows = [(p, some()) for p in rng.sample(who, rng.randint(1, len(who)))]
            tree[path + ("UpdateStorageGroupDataStream" if len(path) == 4 else "UpdateStorageSubGroupDataStream",)] = framed(b"".join(
                b"%d\xb0" % p["id"][0] + b"^".join(o) + b"\xc0" + b"^".join(o.values()) + b"~" for p, o in rows)[:None if rng.random() < .8 else -1])
        tree.setdefault(path)
        if rng.random() < .6:
            shown.append((on_page, [(p, some()) for p in rng.sample(who, rng.randint(1, len(who)))]))

    every = []
    for g in groups:
        path = store + ("Groups", g)
        group(path, g, g)
        every.append(g)
        for s in rng.sample(["a", "NI"], rng.choice([0, 0, 1, 2])):
            group(path + (s,), s, f"{g}-{s}")
            every.append(f"{g}_{s}")
    if shown:
        rows = {}
        for g, own in shown:
            for p, o in own:
                rows.setdefault(p["id"][1], []).append((g.encode(), o))
        body = struct.pack("<I", len(rows))
        for who, own in rows.items():
            body += struct.pack("<I", who) + words([g for g, _ in own]) + words([b"1"] * len(own)) + struct.pack("<I", len(own))
            body += b"".join(words(list(o)) + words(list(o.values())) for _, o in own) + bytes(4)
        tree[ROOT + ("CISSchematic", "SchematicInfoStorage", "PAGE1")] = body
        tree[ROOT + ("CISSchematic", "SchematicInfoStorage", "SchematicInfoStream")] = b"?"
    called = rng.sample([b"Full", b"Lite", b"EU version", b"b", b"A-1"], rng.randint(0 if rng.random() < .1 else 1, 3))
    tree[store + ("BOM", "BOMDataStream")] = listed(called)
    for n in called:
        used = [g.encode() for g in rng.sample(every, rng.randint(0, len(every)))] + [b"CommonNI"] * (rng.random() < .3)
        tree[store + ("BOM", n.decode(), n.decode())] = listed(used)
        done.append(f"variant {n.decode()} {[u.decode() for u in used]}")
    if rng.random() < .15:
        k = rng.choice([k for k in tree if k[0] == "CIS" or "CISSchematic" in k])
        if tree[k]:
            b = bytearray(tree[k])
            b[rng.randrange(len(b))] ^= rng.choice([1, 2, 16])
            tree[k] = bytes(b) if rng.random() < .7 else bytes(b[:-1])
            done.append(f"damaged {k}")


def without(page, rng, part):
    """The page with only some of its things."""
    for name in ("wires", "parts", "globals", "graphics"):
        setattr(page, name, [r for r in getattr(page, name) if rng.random() < part])


def below(tree, strings, rng, source, table, done, some):
    """Folders for the blocks of the page, which the file does not have: all of them, or only some."""
    page = Page(source)
    drawn = [r for r in page.parts if r[0] == 12]
    keep = rng.sample(drawn, rng.randint(1, len(drawn)))
    linked = [r for r in keep if not some or rng.random() < .6] or keep[:1]
    page.parts = [r for r in page.parts if r[0] != 12 or r in keep]
    numbers = {block(r)[0] for r in drawn}
    root = table.root
    ids = {p["id"][1] for p in root["parts"]}
    folders, parts = {}, [p for p in root["parts"] if p["id"][1] not in numbers]
    model = next(p for p in root["parts"] if p["id"][1] in numbers) if numbers & ids else root["parts"][0]
    count = [50000]

    def new(name, pins, deep):
        pages = []
        for k in range(rng.choice([1, 1, 1, 2, 3])):
            p = Page(source)
            p.name = rng.choice([b"PAGE1", b"Main"]) if k == 0 else b"%d - More" % (k + 1)
            p.parts = [r for r in p.parts if r[0] != 12]
            without(p, rng, rng.choice([.15, .4, .8]))
            if deep and rng.random() < .3:
                p.parts.append(rng.choice(drawn))
            known, ends = names(p), []
            for r in p.wires:
                q, _ = wire(r)
                if q[1] in known:
                    ends += [(q[3], q[4], known[q[1]]), (q[5], q[6], known[q[1]])]
            wide = [n for n in dict.fromkeys(pins) if RANGE.fullmatch(n) and rng.random() < .8]
            if wide:
                buses(p, strings, rng, [], wide)
            for i, called in enumerate(pins):
                if called in wide or not ends or rng.random() < .3:
                    continue
                x, y, there = next((e for e in ends if called in e[2]), None) or rng.choice(ends)
                if rng.random() < .5:
                    p.nets = [(called if n in there else n, i) for n, i in p.nets]
                port = rng.random() < .8
                look = rng.choice([b"PORTLEFT-L", b"PORTRIGHT-R", b"PORTBOTH-L"] if port else [b"OFFPAGELEFT-L", b"OFFPAGERIGHT-R"])
                (p.ports if port else p.offpage).append(connector(23 if port else 38, strings, called, look, x, y, 900000 + 10 * i + k, rng.choice([None, (1, 0)])))
            pages.append(p)
        folders[name] = pages

    def used(r, deep, above=()):
        number, name, pins = block(r)
        # No folder holds itself.
        free = [f for f in folders if f not in above]
        folder = rng.choice(free) if free and rng.random() < .25 else name
        while folder in above:
            folder += b"_"
        if folder not in folders:
            new(folder, pins, deep)
        s = empty_scope()
        s["nets"] = [(i + 1000 * rng.choice([0, 0, 1]), n) for i, n in rng.sample(root["nets"], rng.randint(0, len(root["nets"])))]
        for p in root["parts"]:
            if p["id"][1] in numbers or rng.random() < .3:
                continue
            count[0] += 1
            s["parts"].append({**p, "id": (count[0], p["id"][1]), "ref": p["ref"].rstrip(b"0123456789") + b"%d" % count[0], "scope": empty_scope()})
        for p in folders[folder]:
            for r in p.parts:
                if r[0] == 12:
                    s["parts"].append(used(r, False, (*above, folder)))
        count[0] += 1
        return {**model, "id": (count[0], number), "child": folder, "ref": b"", "pins": bytes(2), "scope": s}
    for r in keep:
        if r in linked:
            row = used(r, True)
            parts.append(row)
            done.append(f"{block(r)[1].decode()} -> {row['child'].decode()} ({len(folders[row['child']])})")
    root["parts"] = parts
    for f, pages in folders.items():
        for p in pages:
            tree[("Views", f.decode(), "Pages", p.name.decode())] = p.data()
        tree[("Views", f.decode(), "Schematic")] = folder(tree[ROOT + ("Schematic",)], [p.name for p in pages], f)
    return page


def build(data, seed, only):
    rng, tree, done = random.Random(seed), streams(data), []
    strings = Strings(tree[("Library",)])
    source = tree[ROOT + ("Pages", "PAGE1")]
    page = Page(source)
    kinds = [only] if only else rng.sample(["offpage", "port", "pages", "spare", "block", "part", "bus", "busblock", "units", "picture"], rng.choice([1, 1, 2]))
    if "units" in kinds:
        units(tree, page, strings, rng, done)
        source = page.data()
        if rng.random() < .5:
            kinds.append(rng.choice(["block", "block", "pages", "spare"]))
    if "hash" in kinds:
        prefixes(tree, page, rng, done)
        if rng.random() < .5:
            kinds.append(rng.choice(["block", "pages", "part"]))
    if "cis" in kinds:
        variants(tree, page, strings, rng, done)
        if rng.random() < .3:
            kinds.append(rng.choice(["block", "pages", "part", "hash"]))
    if "picture" in kinds or "emf" in kinds:
        pictures(tree, page, rng, done, "emf" in kinds)
    if "harm" in kinds and rng.random() < .7:
        kinds.append(rng.choice(["spare", "block", "pages"]))
    if "elsewhere" in kinds:
        # Pictures on the pages of other folders and not on the first page.
        other = Page(source)
        pictures(tree, other, rng, done, rng.random() < .3)
        source = other.data()
        kinds.append(rng.choice(["spare", "block"]))
    if "busblock" in kinds:
        # Buses that go into blocks.
        bus_pins(page, rng, done)
        if rng.random() < .5:
            buses(page, strings, rng, done)
        source = page.data()
        kinds.append(rng.choice(["block", "block", "part"]))
    if "block" in kinds or "part" in kinds:
        # With "part" some blocks have no folder, and every page becomes a sheet of its own.
        table = Occurrences(tree[ROOT + ("Hierarchy", "Hierarchy")])
        page = below(tree, strings, rng, source, table, done, "part" in kinds)
        tree[ROOT + ("Hierarchy", "Hierarchy")] = table.data()
    pages = [(b"PAGE1", page)]
    if "pages" in kinds:
        for k in range(rng.randint(1, 3)):
            p = Page(source)
            p.parts = [r for r in p.parts if r[0] != 12 or not {"block", "part"} & {*kinds}]
            p.name = rng.choice([b"PAGE", b"2 - Power", b"10 - uC", b"PAGE1 (2)", b"Sch 3_a", b"B/C"[:1] + b" %d" % k])
            if p.name == b"PAGE" or p.name in [n for n, _ in pages]:
                p.name = b"PAGE%d" % (k + 2)
            without(p, rng, rng.choice([.1, .3, .6]))
            pages.append((p.name, p))
            done.append(f"page {p.name.decode()}")
        if rng.random() < .5:
            without(page, rng, .7)
    for n, p in pages:
        if "offpage" in kinds: join(p, strings, rng, 38, done)
        if "port" in kinds: join(p, strings, rng, 23, done)
        if "bus" in kinds: buses(p, strings, rng, done)
    order = [n for n, _ in pages]
    rng.shuffle(order)
    if len(pages) > 1:
        tree[ROOT + ("Schematic",)] = folder(tree[ROOT + ("Schematic",)], order)
    for n, p in pages:
        tree[ROOT + ("Pages", n.decode())] = p.data()
    if "spare" in kinds:
        for f in rng.sample(["Old", "A spare", "spare"], rng.randint(1, 2)):
            p = Page(source)
            p.name = rng.choice([b"PAGE1", b"Extra"])
            without(p, rng, .2)
            tree[("Views", f, "Pages", p.name.decode())] = p.data()
            tree[("Views", f, "Schematic")] = folder(tree[ROOT + ("Schematic",)], [p.name], f.encode())
            done.append(f"spare {f} {p.name.decode()}")
    if len([f for f in tree if len(f) == 3 and f[2] == "Schematic"]) > 1:
        tree[("Views Directory",)] = directory(tree[("Views Directory",)], [f[1] for f in tree if len(f) == 3 and f[0] == "Views" and f[2] == "Schematic"])
    if "harm" in kinds:
        packages(tree, rng, done)
    tree[("Library",)] = strings.data()
    if "harm" in kinds:
        harm(tree, rng, done)
    return compound(tree), done


def short_package(rng, name, letters, numbers):
    """A changed part the way designs before 2003 keep it: its records have no lengths."""
    head = lambda kind, props=(): bytes([kind]) + struct.pack("<h", len(props)) + b"".join(struct.pack("<2H", *p) for p in props)
    lib, out = word(b"OLD.OLB"), struct.pack("<H", 1)
    out += head(6, [(rng.randrange(40), rng.randrange(40))] * rng.randint(0, 2)) + word(name) + lib + struct.pack("<H", 1) + word(name + b".Normal") + struct.pack("<H", 1)
    box = bytes([40]) + struct.pack("<4i4I", 0, 0, 30, 20, 0, 0, 1, 0)
    line = bytes([41]) + struct.pack("<4i2I", 0, 10, 30, 10, 0, 1)
    text = bytes([46]) + struct.pack("<6i2H", 0, 0, 10, 10, 0, 0, 1, 0) + word(b"old")
    group = bytes([48, 48]) + struct.pack("<3hH", 0, 5, 5, 2) + bytes([41, 0]) + line[1:] + bytes([40, 0]) + box[1:] + word(b"")
    drawn = rng.sample([box, line, text, group], rng.randint(1, 4))
    out += head(24, [(3, 0xFFFF)] * rng.randint(0, 1)) + word(name + b".Normal") + lib + struct.pack("<IH", 48, len(drawn)) + b"".join(drawn) + struct.pack("<4h", 0, 0, 30, 20)
    out += struct.pack("<H", len(numbers))
    for k, _ in enumerate(numbers):
        shown = [head(39) + struct.pack("<H2hHBHB", 5, 3, 3, 1, 48, 0x100, 0)] * rng.randint(0, 1)
        out += head(26) + word(b"P%d" % k) + struct.pack("<4iHHI", 0, 10 * k, -10, 10 * k, 1, 0, 4) + bytes([26, 0, 0, 0]) + struct.pack("<H", len(shown)) + b"".join(shown)
    out += struct.pack("<H", 0) + word(b"") + word(b"") + word(b"X") + word(b"") + struct.pack("<H", rng.choice([0, 2]))
    out += head(31) + word(name) + lib + word(rng.choice([b"", letters])) + word(b"") + word(b"OLDCASE") + struct.pack("<H", 1)
    return out + head(32) + word(b"") + word(b"") + struct.pack("<H", len(numbers)) + b"".join(word(n) + b"\x7f" for n in numbers)


def packages(tree, rng, done):
    """Parts that were changed in the design, each in a stream of its own."""
    lists = cache_items(tree[("Cache",)])
    for name, rows in rng.sample([p for p in lists[3] if p[1]], rng.randint(1, 4)):
        path = ("Packages", name.decode())
        if rng.random() < .3:
            tree[path] = short_package(rng, name, b"R", [b"1", b"2"])
            done.append(f"short package {name.decode()}")
            continue
        cells = [r[0][2] for n, r in lists[2] if n == name and r]
        looks = [r[0][2] for n, r in lists[1] if n == name + b".Normal" and r]
        tree[path] = struct.pack("<H", len(cells)) + b"".join(c + struct.pack("<H", len(looks)) + b"".join(looks) for c in cells) + rows[0][2]
        done.append(f"package {name.decode()}")
    tree[("Packages",)] = None


def harm(tree, rng, done):
    """Streams that end early, are gone or have a byte changed."""
    read = [k for k in tree if tree[k] and (k in [("Cache",), ("Views Directory",)] or k[0] == "Packages" or k[-1] == "Schematic" or "Pages" in k or k[-2:] == ("Hierarchy", "Hierarchy"))]
    for k in rng.sample(read, min(len(read), rng.choice([1, 2, 2, 3, 5]))):
        b, how = tree[k], rng.choice(["byte", "byte", "end", "more", "gone", "empty"])
        at = rng.randrange(len(b))
        if how == "gone" and "Pages" not in k:
            del tree[k]
        else:
            tree[k] = {"byte": b[:at] + bytes([rng.choice([0, 1, 255, b[at] ^ 4])]) + b[at + 1:], "end": b[:at], "more": b + bytes(rng.randint(1, 9)), "empty": b"\0"}.get(how, b)
        done.append(f"{how} {'/'.join(k)} {at:#x}")


def pictures(tree, page, rng, done, newer=False):
    """Bitmaps, files behind bitmaps and OLE objects: on the page, in the title block and in the symbols of parts.
    With `newer`, only metafiles that hold an EMF, and more of them."""
    import importlib.util, io
    # A copy of its own, as designs are made at the same time.
    of = importlib.util.spec_from_file_location("picture_cases", Path(__file__).with_name("sch_pads_picture_cases.py"))
    other = importlib.util.module_from_spec(of)
    of.loader.exec_module(other)
    other.R = rng
    of = importlib.util.spec_from_file_location("emf_cases", Path(__file__).with_name("emf_cases.py"))
    within = importlib.util.module_from_spec(of)
    of.loader.exec_module(within)

    def payload():
        """The data of a picture, and what it is."""
        def dib():
            """Without color masks: KiCad counts those twice, and the last pixels are what was in memory."""
            while True:
                d = other.bitmap()[14:]
                if struct.unpack_from("<I", d, 16)[0] != 3:
                    return d

        how = rng.choice(["dib", "dib", "own", "own", "wmf", "wmf", "wmf", "contents", "native", "packed", "shown", "none", "odd", "emf"]) if not newer else "emf"
        if how == "dib":
            return dib(), how
        if how == "odd":
            return rng.choice([b"\x89PNG1234", b"BM12", b"\xd7\xcd\xc6\x9a99", b"\xd0\xcf\x11\xe0" + bytes(9), bytes(40) + b"EMF ", b"\1\2\xab"]), how
        try:
            from PIL import Image
            w, h = rng.randint(1, 60), rng.randint(1, 50)
            image = Image.frombytes(rng.choice(["RGB", "L"]), (w, h), rng.randbytes(w * h * 3)) if rng.random() < .7 else Image.frombytes("RGBA", (w, h), rng.randbytes(w * h * 4))
            made = io.BytesIO()
            kind = "PNG" if image.mode == "RGBA" or rng.random() < .6 else "JPEG"
            image.save(made, kind, **({"dpi": (rng.choice([72, 96, 300]),) * 2} if rng.random() < .5 else {}))
            made = made.getvalue()
        except ImportError:
            made, kind = other.bitmap(), "BMP"
        if PICTURES and rng.random() < .5:
            kind = rng.choice(sorted(PICTURES))
            made = PICTURES[kind]
        if how == "own":
            w, h = rng.randint(1, 9), rng.randint(1, 9)
            size = str(len(made)).encode()
            return struct.pack("<IiiHHIIiiII", 40, w, h, 1, 24, 0, 0, 0, 0, 0, 0) + rng.randbytes((w * 24 + 31) // 32 * 4 * h) + b"~~CI_IMAGE~~\0" + bytes([len(size)]) + size + made, how + kind
        native = lambda d: struct.pack("<I", len(d)) + d
        def holds():
            d = within.carried(rng, within.emf(rng), other.metafile() if rng.random() < .3 else None)
            return {("\2OlePres000",): bytes(4) + struct.pack("<I", 3) + bytes(32) + d} if rng.random() < .6 else {("CONTENTS",): d}

        inside = {
            "emf": holds,
            "wmf": lambda: {("\2OlePres000",): bytes(4) + struct.pack("<I", 3) + bytes(32) + other.metafile()} if rng.random() < .6 else {("CONTENTS",): other.metafile()},
            "contents": lambda: {("CONTENTS",): rng.choice([made, other.bitmap(), dib()])},
            "shown": lambda: {("\2OlePres000",): bytes(4) + struct.pack("<I", 8) + bytes(32) + dib()},
            "native": lambda: {("\1Ole10Native",): native(rng.choice([made, other.bitmap(), dib()]))},
            "packed": lambda: {("\1Ole10Native",): native(b"\2\0name\0C:\\path\0" + bytes(4) + struct.pack("<I", 5) + b"temp\0" + native(made))},
            "none": lambda: {("Other",): b"nothing here"},
        }[how]()
        file = compound(inside)
        return struct.pack("<I", len(file) + 22) + bytes(18) + struct.pack("<I", len(file)) + file, how

    def drawn(x, y, most=90):
        data, how = payload()
        w, h = rng.randint(1, most), rng.randint(1, most)
        old = rng.random() < .4
        body = struct.pack("<4i", *((x, y, x + w, y + h) if rng.random() < .8 else (x + w, y + h, x, y))) + bytes(16) + (struct.pack("<I", len(data)) if old else b"") + data
        done.append(f"picture {how} {w}x{h}")
        return bytes([47, 47] if old else [90, 90]) + struct.pack("<2I", len(body) + 8, 0) + body + MARK + bytes(4)

    for _ in range(6 if newer else rng.randint(1, 2)):
        x, y = rng.randint(50, 1500), rng.randint(50, 1000)
        shape = record(2, word(b"") + word(b"") + struct.pack("<IH", 48, 1) + drawn(x, y, 300) + bytes(8))
        kind = rng.choice([62, 89, 89])
        page.graphics.append(record(kind, bytes(8) + word(b"") + struct.pack("<I6h", rng.randrange(1 << 20), y, x, y, x, x, y) + bytes([rng.choice([48, 8, 47]), 0, 0, 0]) + bytes(2) + b"\2" + shape))
        done.append(f"on page {kind}")
    if rng.random() < (.1 if newer else .8):
        lists = cache_items(tree[("Cache",)])
        for name in rng.sample([b"TitleBlock0", b"VCC", b"RESISTOR.Normal", b"LED.Normal", b"CON_2PIN.Normal", b"ZENER.Normal"], 2):
            for group in lists:
                for n, rows in group:
                    if n != name:
                        continue
                    for i, (source, stamp, r) in enumerate(rows):
                        # The first thing the symbol draws, after its two names and its color.
                        a = body_at(r, 0)[0]
                        at = a + 6 + sum(struct.unpack_from("<H", r, q)[0] for q in (a, a + 3 + struct.unpack_from("<H", r, a)[0])) + 4
                        new = drawn(rng.randint(-20, 40), rng.randint(-20, 40))
                        b = bytearray(r[:at] + struct.pack("<H", struct.unpack_from("<H", r, at)[0] + 1) + new + r[at + 2:])
                        for q in range(0, 9 * LONG.get(r[0], 2) - 9, 9):
                            size = struct.unpack_from("<I", r, q + 1)[0]
                            if q + 9 + size > at:
                                struct.pack_into("<I", b, q + 1, size + len(new))
                        rows[i] = (source, stamp, bytes(b))
                        done.append(f"in {name.decode()}")
        tree[("Cache",)] = cache_data(lists)


def folder(b, order, name=b"SCHEMATIC1"):
    """The stream that says which pages a folder has, the last one first."""
    a = body_at(b, 0)[0]
    q = a + 3 + struct.unpack_from("<H", b, a)[0]
    stamp, n, q = b[q:q + 4], struct.unpack_from("<H", b, q + 4)[0], q + 6
    for _ in range(n):
        q += 3 + struct.unpack_from("<H", b, q)[0]
    return b[:a] + word(name) + stamp + struct.pack("<H", n if not order else len(order)) + b"".join(word(n) for n in reversed(order)) + b[q:]


def directory(b, folders):
    """The stream with the folders of the design."""
    n = struct.unpack_from("<H", b, 6)[0]
    row = b[6 + n + 3:]
    return b[:4] + struct.pack("<H", len(folders)) + b"".join(word(f.encode()) + row for f in folders)


def nets(out):
    """The pins on each net of an imported design, as KiCad reads it back."""
    to = out / "nets.net"
    r = subprocess.run([KICAD, "sch", "export", "netlist", "--format", "orcadpcb2", "-o", str(to), str(out / "out.kicad_sch")], capture_output=True, timeout=120)
    if r.returncode or not to.exists():
        return None
    groups = {}
    part = ""
    for l in to.read_text(errors="replace").splitlines():
        w = l.split()
        if l.startswith(" ( ") and len(w) > 3:
            part = w[3]
        elif l.startswith("  (") and len(w) >= 3:
            groups.setdefault(w[2], set()).add((part, w[1]))
    return sorted(sorted(g) for g in groups.values())


def varies(source, at, first, tries=5):
    """Whether KiCad makes something else of the same file when it runs again: it gives some items random ids and goes by them."""
    return any(compare(first, run(KICAD, source, at / f"again{k}"), [])[0] == "differ" for k in range(tries))


def one(cli, data, seed, only, keep):
    new, done = build(data, seed, only)
    with tempfile.TemporaryDirectory(prefix="orcad-") as t:
        at = Path(keep, str(seed)) if keep else Path(t)
        at.mkdir(parents=True, exist_ok=True)
        (at / "in").mkdir()
        source = at / "in" / "case.DSN"
        source.write_bytes(new)
        ours = run(cli, source, at / "ours")
        if ours[0] == 2 and not ours[3]:
            return seed, "left", done, "\n".join(ours[2])
        theirs = run(KICAD, source, at / "kicad")
        if theirs[0] < 0 <= ours[0]:
            return seed, "KiCad crashed", done, ""
        how, done, bad = compare(theirs, ours, done)
        said = [" ".join(r[2]).split("'")[0] for r in (theirs, ours)]
        if how == "differ" and theirs[0] == ours[0] == 3 and said[0] == said[1] and "'" in " ".join(ours[2]):
            # Which of the nets at fault it names first goes by KiCad's hash tables.
            how, bad = "same refusal but for the nets it names", ""
        if how == "differ" and theirs[0] == ours[0] == 0 and varies(source, at, theirs):
            own = nets(at / "ours")
            if own and own == nets(at / "kicad"):
                how, bad = "same nets where KiCad's own runs differ", ""
        return seed, how, done, bad


def main():
    cli, data = os.path.abspath(sys.argv[1]), Path(sys.argv[2]).read_bytes()
    if os.environ.get("KINDS"):
        other_pictures()
    first, n = int(os.environ.get("SEED", "1")), int(os.environ.get("N", "40"))
    counts = Counter()
    with concurrent.futures.ThreadPoolExecutor(6) as pool:
        for seed, how, done, bad in pool.map(lambda s: one(cli, data, s, os.environ.get("ONLY"), os.environ.get("KEEP")), range(first, first + n)):
            counts[how] += 1
            if how in ("differ", "left"):
                print(how, seed, done, "\n   " + bad[:int(os.environ.get("SHOW", "700"))].replace("\n", "\n   ") if bad else "")
    print(", ".join(f"{v} {k}" for k, v in sorted(counts.items())), f"of {n}")
    return 1 if counts["differ"] else 0


if __name__ == "__main__":
    sys.exit(main())
