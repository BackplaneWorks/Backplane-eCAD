#!/usr/bin/env python3
"""Random libraries of Easy-PC and DesignSpark, for `foreign_library_diff.py`.

    easypc_libraries.py FOLDER [COUNT] [SEED] [KIND]

makes FOLDER/<n>.psl with footprints, FOLDER/<n>.ssl with symbols, and FOLDER/c<n>/<n>.cml with components, which have their
symbols in libraries beside them. KIND `changed` makes files with something wrong in them, `odd` ones with names that are
hard to read. KiCad has no such library among its test files; see sch_easypc_cases.py for how these are made."""
import random, struct, sys
from pathlib import Path

sys.dont_write_bytecode = True
import sch_easypc_cases as cases
import easypc_pcb_import as boards
from sch_easypc_cases import O, words

HIDDEN = "#!\\/:*?\"<>|"
ITEMS = ["SO8", "R0603", "A/B", "x:y", "DIP 14", "a\\b", "<1>", "é µ", "Ω", "what?", "#1", "a|b", "~{x}", "n{colon}", "{", "{lt", "so8", "A \"q\"", "tab\there"]


class Archive(boards.Archive):
    """An item of a library: what has no owner goes by the version read last."""
    @property
    def version(self): return self.reading
    @version.setter
    def version(self, v): pass


def hidden(name):
    """A name as the file has it, without the letters that it cannot hold."""
    return "".join(chr(6 + HIDDEN.index(c)) if c in HIDDEN else c for c in name)


def item(r, product, o):
    a = Archive(r, product)
    a.obj(o)
    data = bytes(a.out)
    return data + (r.randbytes(r.randint(1, 9)) if r.random() < .1 else b"")


def frame(r, kind, product):
    streams = [("\x05FileType", kind.encode() + r.choice([b"", b"\n", b"\nmore"]))]
    n = struct.pack("<i", product)
    made = {1: [None, b"", b"abc", n, bytes(4), bytes(8)]}.get(product, [n, bytes(4) + n, n + n[:0], b"\xff" * 4 + n, n[:3] + b"\xff" + n])
    how = r.choice(made)
    if how is not None: streams.append(("\x05LibFormat", how))
    if r.random() < .5: streams.append(("\x05SummaryInformation", cases.summary(r)))
    return streams


def names(r, n):
    out = [r.choice(ITEMS + ["ITEM %d" % k] * 12) for k in range(n)]
    if n > 2 and r.random() < .2: out[1], out[2] = out[0], out[0] + " (2)"
    if n > 1 and r.random() < .2: out[-1] = out[0]
    return out


def pick(r): return r.choice(cases.VERSIONS), r.choice([1, 1, 0x943e3, 0xcf153, 0xe002e, 0x311f3])


def finish(r, kind, streams):
    """The file, with something wrong in it if so asked."""
    if kind != "changed": return cases.compound(streams)
    how = r.random()
    own = [k for k, x in enumerate(streams) if x[0][0] != "\x05"]
    if how < .6 and own:
        k = r.choice(own)
        name, data = streams[k]
        if isinstance(data, list):
            if data:
                i = r.randrange(len(data))
                data[i] = (data[i][0], cases.damaged(r, data[i][1])) if data[i][1] else data[i]
        elif data: streams[k] = (name, cases.damaged(r, data))
    elif how < .7 and own:
        k = r.choice(own)
        name, data = streams[k]
        streams[k] = (name, r.choice([[], [("x", b"x")], b"", b"\0\0", b"\x01\x80"]))
    elif how < .78: streams[0] = ("\x05FileType", r.choice([b"PCB Design", b"Schematic Design\n", b"PCB Symbol Library\n", b"Schematic Symbol Library", b"Component Library", b"Foo\0bar\n", b"", b"PCB Symbol Library \n"]))
    elif how < .84: streams[:] = [x for x in streams if x[0][0] != "\x05" or x[0] == "\x05LibFormat" or r.random() < .5]
    elif how < .9 and own:
        data = streams[own[0]][1]
        if isinstance(data, list): data[:] = [x for x in data if r.random() < .6]
        else: streams.append(("more", [("x", b"y")]))
    whole = cases.compound(streams)
    if how < .9: return whole
    for _ in range(r.choice([1, 1, 2])):
        at, n = r.choice([r.randrange(8, 80), r.randrange(len(whole))]), r.choice([1, 2, 4])
        root = whole.find("Root".encode("utf-16le"))
        if root > 0 and r.random() < .6: at = root + 128 * r.randrange(5) + r.choice([0, 64, 66, 68, 72, 76, 116, 120])
        whole = whole[:at] + r.choice([bytes(n), b"\xff" * n, r.randbytes(n), r.randrange(12).to_bytes(n, "little")]) + whole[at + n:]
    return whole if r.random() < .9 else whole[:r.randrange(len(whole))]


def footprints(r, kind):
    v, product = pick(r)
    streams = frame(r, "PCB Symbol Library", product)
    for name in names(r, r.randint(0, 5)):
        own = v if r.random() < .8 else r.choice(cases.VERSIONS)
        d = boards.Draw(r, own, own, 1)
        d.product = product
        s = d.symbol(name if r.random() < .8 else r.choice(ITEMS), r.choice([0, 1, 2, 3, 6, 8]))
        s.origin.layer = r.choice([None, d.any_layer()])
        for p in s.pads.items:
            p.style = r.choice(d.pads) if r.random() < .99 else None
            p.layer = r.choice([None, d.all, d.all, d.front, d.back, d.copper_layers[0]])
            if r.random() < .05: p.number = r.randint(-1, 9)
        if kind == "odd": boards.odd_board(r, d, s)
        streams.append((hidden(name), item(r, product, s)))
    return finish(r, kind, streams)


def symbols(r, kind, known=None):
    """A library of symbols; `known` gets their names and how many pins each has."""
    v, product = pick(r)
    streams = frame(r, "Schematic Symbol Library", product)
    for name in names(r, r.randint(0 if known is None else 1, 5)):
        own = v if r.random() < .8 else r.choice(cases.VERSIONS)
        d = cases.Draw(r, own, own, 1)
        d.own_old = r.random() < .15
        pins = r.choice([0, 1, 2, 2, 4, 6])
        s = d.symbol(name if r.random() < .8 else r.choice(ITEMS), pins)
        if r.random() < .1:
            for p in s.pads.items: p.number = r.choice([p.number, 0, -1, 99])
        if kind == "odd": cases.odd_words(r, s)
        if known is not None: known[name] = pins
        streams.append((hidden(name), item(r, product, s)))
    return finish(r, kind, streams)


def components(r, kind, known, libraries):
    v, product = pick(r)
    streams = frame(r, "Component Library", product)
    for name in names(r, r.randint(1, 4)):
        own = v if r.random() < .8 else r.choice(cases.VERSIONS)
        d = cases.Draw(r, own, own, 1)
        d.own_old = r.random() < .15
        file = r.choice(list(known))
        chosen = [r.choice(list(known[file])) for _ in range(r.choice([1, 1, 1, 2, 2, 3, 0]))]
        if len(chosen) > 1 and r.random() < .4: chosen = chosen[:1] * len(chosen)
        group = [O("CSymbol", name=s, pads=O("CFreePadArray", items=[None] * known[file][s])) for s in chosen]
        part = d.part(name if r.random() < .8 else r.choice(ITEMS), len(group), group, True)
        scm = part.scm
        for g, s in zip(scm.gates.items, chosen):
            g.name = s if r.random() < .985 else "none"
            g.library = r.choice(["", "", "C:\\Easy-PC\\Library\\", "..\\", "D:", "lib/"]) + (file if r.random() < .8 else file.upper())
            if r.random() < .01: g.library = r.choice(["", "gone.ssl", "C:\\"])
        if r.random() < .02: scm.gates = r.choice([None, words("CDesignList", scm, scm.gates.items), words("CGateArray", scm, scm.gates.items + [None])])
        packages = r.sample(["SO8", "PK", "DIP/8", "é"], r.choice([0, 1, 1, 2, 3]))
        scm.package = r.choice(packages + ["none"] if r.random() < .3 or not packages else packages)
        if kind == "odd": cases.odd_words(r, scm)
        held = [("[ScmComponent]", item(r, product, scm))]
        first = None
        for p in packages:
            b = d.part("x", len(group), group, True).board
            b.package = p
            b.library = r.choice(["", "parts.psl", "C:\\Easy-PC\\My parts.psl", "a.b.psl", ".psl", "D:x"])
            if first and r.random() < .4: b.maps = first.maps
            first = first or b
            if kind == "odd": cases.odd_words(r, b)
            held.append((hidden(p), item(r, product, b)))
        streams.append((hidden(name), held))
    return finish(r, kind, streams)


def main():
    sys.setrecursionlimit(100000)
    folder, count, seed = Path(sys.argv[1]), int(sys.argv[2]) if len(sys.argv) > 2 else 40, int(sys.argv[3]) if len(sys.argv) > 3 else 1
    kind = sys.argv[4] if len(sys.argv) > 4 else ""
    folder.mkdir(parents=True, exist_ok=True)
    for k in range(count):
        r = random.Random(f"library {seed}/{k}")
        if k % 3 == 0: (folder / f"{k}.psl").write_bytes(footprints(r, kind))
        elif k % 3 == 1: (folder / f"{k}.ssl").write_bytes(symbols(r, kind))
        else:
            home = folder / f"c{k}"
            home.mkdir(exist_ok=True)
            known = {}
            hurt = kind if r.random() < .3 or kind == "odd" else ""
            for n in range(r.choice([1, 1, 2])): (home / f"syms{n}.ssl").write_bytes(symbols(r, hurt, known.setdefault(f"syms{n}.ssl", {})))
            (home / f"{k}.cml").write_bytes(components(r, "" if hurt == "changed" else kind, known, None))


if __name__ == "__main__": main()
