#!/usr/bin/env python3
"""`sch import` of OrCAD Capture designs, ours against KiCad's, on designs put together from the one in KiCad's tests.

    sch_orcad_designs.py path/to/kicad_cli CLAYR6.DSN

Where sch_orcad_cases.py changes bytes where they lie, this adds what that design does not have: off-page connectors,
ports, buses, more pages, folders that nothing links to, and blocks with pages below them. SEED, N, ONLY, KEEP and
SHOW as there. An exit of 254 counts as left to KiCad.
"""
import concurrent.futures, os, random, re, struct, sys, tempfile
from collections import Counter
from pathlib import Path

from orcad_design import MARK, Occurrences, Page, block, body_at, compound, empty_scope, record, streams, word
from sch_orcad_cases import KICAD, compare, run

ROOT = ("Views", "SCHEMATIC1")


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
            for i, called in enumerate(pins):
                if not ends or rng.random() < .3:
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
    kinds = [only] if only else rng.sample(["offpage", "port", "pages", "spare", "block", "part"], rng.choice([1, 1, 2]))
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
    tree[("Library",)] = strings.data()
    return compound(tree), done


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
        how, done, bad = compare(theirs, ours, done)
        said = [" ".join(r[2]).split("'")[0] for r in (theirs, ours)]
        if how == "differ" and theirs[0] == ours[0] == 3 and said[0] == said[1] and "'" in " ".join(ours[2]):
            # Which of the nets at fault it names first goes by KiCad's hash tables.
            how, bad = "same refusal but for the nets it names", ""
        return seed, how, done, bad


def main():
    cli, data = os.path.abspath(sys.argv[1]), Path(sys.argv[2]).read_bytes()
    first, n = int(os.environ.get("SEED", "1")), int(os.environ.get("N", "40"))
    counts = Counter()
    with concurrent.futures.ThreadPoolExecutor(6) as pool:
        for seed, how, done, bad in pool.map(lambda s: one(cli, data, s, os.environ.get("ONLY"), os.environ.get("KEEP")), range(first, first + n)):
            counts[how] += 1
            if not how.startswith("same"):
                print(how, seed, done, "\n   " + bad[:int(os.environ.get("SHOW", "700"))].replace("\n", "\n   ") if bad else "")
    print(", ".join(f"{v} {k}" for k, v in sorted(counts.items())), f"of {n}")
    return 1 if counts["differ"] else 0


if __name__ == "__main__":
    sys.exit(main())
