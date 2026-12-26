#!/usr/bin/env python3
"""`sch import` of OrCAD Capture designs, ours against KiCad's, on variants of the design in KiCad's tests.

    sch_orcad_cases.py path/to/kicad_cli CLAYR6.DSN

No other Capture design is at hand, so its bytes are changed where they lie: words of texts, fonts, names of
nets, places of wires, turned graphics. SEED and N pick the cases, ONLY one kind of change, KEEP a folder for them.
Counts as different: exit status, messages, report, library, table and sheets, with ids and their order.
Counted by themselves: sheets that only differ in which id a wire has that KiCad joined of two. That hangs on the
shape of its item tree, which any change elsewhere on the sheet can turn around.
"""
import concurrent.futures, difflib, os, random, re, struct, subprocess, sys, tempfile
from collections import Counter
from pathlib import Path

KICAD = os.environ.get("KICAD", str(Path.home() / ".backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli"))
MARK = bytes.fromhex("ffe45c39")


class Box:
    """A compound file: where each byte of each stream lies."""
    def __init__(self, d):
        self.d, u32 = d, lambda at: struct.unpack_from("<I", d, at)[0]
        self.big, self.small = 1 << struct.unpack_from("<H", d, 30)[0], 1 << struct.unpack_from("<H", d, 32)[0]
        fat = []
        for i in range(min(109, u32(44))):
            at = (u32(76 + 4 * i) + 1) * self.big
            fat += struct.unpack_from(f"<{self.big // 4}I", d, at)
        chain = lambda s: iter(lambda st=[s]: (st[0], st.__setitem__(0, fat[st[0]]))[0] if st[0] < 0xfffffffa else None, None)
        flat = lambda s: [((k + 1) * self.big) for k in chain(s)]
        mini = [struct.unpack_from("<I", d, at + 4 * i)[0] for at in flat(u32(60)) for i in range(self.big // 4)] if u32(60) < 0xfffffffa else []
        entries = [d[at + 128 * i:at + 128 * i + 128] for at in flat(u32(48)) for i in range(self.big // 128)]
        root = flat(struct.unpack_from("<I", entries[0], 116)[0])
        self.streams = {}
        for n, e in enumerate(entries):
            if e[66] != 2:
                continue
            name = e[:struct.unpack_from("<H", e, 64)[0] - 2].decode("utf-16le")
            start, size = struct.unpack_from("<IQ", e, 116)
            if size < 4096:
                at, k = [], start
                while k < 0xfffffffa:
                    off = k * self.small
                    at += range(root[off // self.big] + off % self.big, root[off // self.big] + off % self.big + self.small)
                    k = mini[k]
            else:
                at = [q for s in flat(start) for q in range(s, s + self.big)]
            self.streams[(n, name)] = at[:size]

    def read(self, key): return bytes(self.d[q] for q in self.streams[key])


def lzts(b):
    """Words written with their length before them and a zero behind."""
    i = 0
    while i + 3 < len(b):
        n = b[i] | b[i + 1] << 8
        w = b[i + 2:i + 2 + n]
        if 0 < n < 200 and len(w) == n and i + 2 + n < len(b) and b[i + 2 + n] == 0 and all(32 <= c < 127 for c in w):
            yield i + 2, w
            i += n + 3
        else:
            i += 1


def wires(b):
    at = b.find(MARK)
    while at >= 0:
        if at + 36 <= len(b):
            q = struct.unpack_from("<7i", b, at + 8)
            if 0 < q[0] and 0 < q[1] and all(0 <= v < 4000 for v in q[3:]) and (q[3] == q[5]) != (q[4] == q[6]) and q[2] in range(0, 64):
                yield at + 8, q
        at = b.find(MARK, at + 1)


def change(data, rng, only):
    box, out = Box(data), bytearray(data)
    page = max((k for k in box.streams if box.streams[k]), key=lambda k: len(list(wires(box.read(k)))))
    library = next(k for k in box.streams if k[1] == "Library")
    done = []

    def put(key, at, raw):
        for i, c in enumerate(raw):
            out[box.streams[key][at + i]] = c

    b = box.read(page)
    kinds = [only] if only else rng.sample(["text", "font", "net", "wire", "turn"], rng.choice([1, 1, 2]))
    for kind in kinds:
        if kind == "text":
            hits = [(at, w) for at, w in lzts(b) if b" " in w or w.isdigit() or w == b"SOURCE"]
            for at, w in rng.sample(hits, min(len(hits), rng.randint(1, 6))):
                new = bytes(rng.choice(b"WiMl1 .,AVTo~{}_^$8gj\xb5\xe9") for _ in w)
                put(page, at, new)
                done.append(f"text {w} {new}")
        elif kind == "font":
            l = box.read(library)
            for m in rng.sample(list(re.finditer(rb"(Arial|Courier New)\0", l)), 3):
                name = m.group(1)
                new = rng.choice([b"Times", b"Arial"] if len(name) == 5 else [b"Courier New", b"Verdana\0\0\0\0", b"DejaVu Sans"])
                put(library, m.start(), new)
                if rng.random() < .5:
                    put(library, m.start() - 12, struct.pack("<i", rng.choice([400, 700])))
                if rng.random() < .3:
                    put(library, m.start() - 8, bytes([rng.choice([0, 1])]))
                done.append(f"font {name} {new}")
        elif kind == "net":
            hits = [(at, w) for at, w in lzts(b) if re.fullmatch(rb"N\d+|[A-Z][A-Z0-9_]{2,}", w)]
            for at, w in rng.sample(hits, min(len(hits), rng.randint(1, 4))):
                other = rng.choice([v for _, v in hits if len(v) == len(w)] + [w[:-1] + b"7"])
                put(page, at, other)
                done.append(f"net {w} {other}")
        elif kind == "wire":
            hits = list(wires(b))
            for at, q in rng.sample(hits, min(len(hits), rng.randint(1, 3))):
                q = list(q)
                k = rng.randint(3, 6)
                by = rng.choice([-20, -10, 10, 20])
                q[k] += by
                if (q[3] == q[5]) == (q[4] == q[6]):
                    q[k - 2 if k > 4 else k + 2] += by
                put(page, at, struct.pack("<7i", *q))
                done.append(f"wire {q}")
        elif kind == "turn":
            # Graphics on the page: the byte before two zeros and the count of shown names.
            hits = [(at, w) for at, w in lzts(b) if b" " in w or w.isdigit()]
            at, w = rng.choice(hits)
            put(page, at + rng.randrange(len(w)), rng.choice([b"\n", b"\r", b"Q"]))
            done.append(f"turn {w}")
    return bytes(out), done


def without_joined_ids(a, b):
    """Both sheets with the same id for wires that lie alike, in one order."""
    def parts(t):
        out = re.split(r"\n(?=\t\()", t)
        return sorted(re.sub(r'\(uuid "[^"]*"\)', "", p).rstrip(") \n") if p.startswith(("\t(wire", "\t(bus\n")) else p.rstrip(") \n") for p in out)
    return tuple(parts(a)), tuple(parts(b))


def run(cli, source, out):
    out.mkdir()
    env = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1")
    r = subprocess.run([cli, "sch", "import", "--report-format", "json", "--report-file", str(out / "report.json"), "-o", str(out / "out.kicad_sch"), str(source)],
                       capture_output=True, text=True, errors="replace", env=env, timeout=120)
    clean = lambda s: sorted(re.sub(r"^\d\d:\d\d:\d\d(?: [AP]M)?: ", "", l) for l in s.replace(str(out), "OUT").splitlines())
    return r.returncode, clean(r.stdout), clean(r.stderr), {f.name: f.read_text(errors="replace") for f in out.iterdir()}


def one(cli, data, seed, only, keep):
    rng = random.Random(seed)
    new, done = change(data, rng, only)
    with tempfile.TemporaryDirectory(prefix="orcad-") as t:
        folder = Path(keep, str(seed)) if keep else Path(t)
        folder.mkdir(parents=True, exist_ok=True)
        source = folder / "case.DSN"
        source.write_bytes(new)
        ours = run(cli, source, folder / "ours")
        if ours[0] == 2 and not ours[3]:
            return seed, "left", done, ""
        kicad = run(KICAD, source, folder / "kicad")
    bad, ids = "", False
    for word, a, b in zip(("status", "stdout", "stderr"), kicad, ours):
        if a != b:
            bad += f"{word}: {a} / {b}\n"
    for name in sorted(kicad[3].keys() | ours[3].keys()):
        a, b = kicad[3].get(name, ""), ours[3].get(name, "")
        if a != b and name.endswith(".kicad_sch") and len(set(without_joined_ids(a, b))) == 1:
            ids = True
        elif a != b:
            bad += f"{name}:\n" + "\n".join(difflib.unified_diff(a.splitlines(), b.splitlines(), "KiCad", "ours", "", "", 1, ""))[:1500] + "\n"
    return seed, "differ" if bad else "same but for a joined wire's id" if ids else "same", done, bad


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
