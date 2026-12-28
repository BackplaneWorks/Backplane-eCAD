"""Random enhanced metafiles (EMF), and the older ones (WMF) that carry them in their comments."""
import math
import struct

FONTS = ["Arial", "Calibri", "Carlito", "Source Sans Pro", "Source Sans 3", "Times New Roman", "Courier New", "Nimbus Sans", "Source Sans Pro Semibold", "arial", "", "Verdana, Arial"]
WORDS = "The quick brown fox jumps over 13 lazy dogs. AVAToWaPA fi ffl R1 +3V3 10k 4,7µF ±5% Ω ÄÖÜß éñç € <&> \"x\" 'y'"


def record(kind, *parts):
    b = b"".join(p if isinstance(p, bytes) else struct.pack("<I", p & 0xFFFFFFFF) for p in parts)
    b += bytes(-len(b) % 4)
    return struct.pack("<II", kind, len(b) + 8) + b


def emf(R):
    """A drawing with most of what these files can hold."""
    X, Y = R.choice([(400, 300), (4000, 2250), (90, 120), (20000, 9000), (1000, 1000)])
    ox, oy = R.choice([(0, 0), (0, 0), (R.randint(-X // 3, X // 3), R.randint(-Y // 3, Y // 3))])
    out, slots, saved, paths = [], {}, 0, 0
    put = lambda kind, *a: out.append(record(kind, *a))
    pt = lambda: (R.randint(ox, ox + X), R.randint(oy, oy + Y))
    color = lambda: R.choice([0, 0xFF, 0xFFFFFF, R.randrange(1 << 24), R.randrange(1 << 24)])
    real = lambda *v: struct.pack(f"<{len(v)}f", *v)

    def box():
        (a, b), (c, d) = pt(), pt()
        return (a, b, c, d) if R.random() < .1 else (min(a, c), min(b, d), max(a, c), max(b, d))

    def points(n):
        x, y = pt()
        near = R.random() < .5
        for _ in range(n):
            yield x, y
            x, y = (x + R.randint(-X // 6, X // 6), y + R.randint(-Y // 6, Y // 6)) if near else pt()

    def pack(p, small):
        return b"".join(struct.pack("<hh" if small else "<ii", *(max(-32768, min(32767, v)) if small else v for v in q)) for q in p)

    def lines():
        small = R.random() < .5
        kind = R.choice([2, 3, 3, 4, 4, 5, 6])
        n = R.randint(0, 9) if kind in (3, 4, 6) else 3 * R.randint(1, 4) + (kind == 2) + (R.randint(0, 2) if R.random() < .1 else 0)
        put(kind + (83 if small else 0), *box(), n, pack(points(n), small))

    def many():
        small, area = R.random() < .5, R.random() < .6
        n = [R.randint(2, 6) for _ in range(R.randint(1, 4))]
        if R.random() < .05:
            n[0] = 0
        put((8 if area else 7) + (83 if small else 0), *box(), len(n), sum(n), *n, pack(points(sum(n)), small))

    def arcs():
        k = R.random()
        if k < .3:
            put(42, *box())
        elif k < .5:
            put(43, *box())
        elif k < .62:
            put(44, *box(), R.randint(0, X // 4), R.randint(0, Y // 4))
        elif k < .92:
            b = box()
            a, c = (pt(), pt()) if R.random() < .9 else (((b[0] + b[2]) // 2, b[1]), (b[2], (b[1] + b[3]) // 2))
            put(R.choice([45, 46, 47, 55]), *b, *a, *c)
        else:
            put(41, *pt(), R.randint(0, X // 3), real(R.uniform(0, 360), R.uniform(-360, 360)))

    def free():
        return R.choice([i for i in range(1, 9) if i not in slots] or list(slots))

    def things():
        k, i = R.random(), free()
        if k < .4:
            style = R.choice([0, 0, 0, 1, 2, 3, 4, 5, 6]) | R.choice([0, 0x100, 0x200]) | R.choice([0, 0x1000, 0x2000])
            wide = R.choice([0, 1, X // 200, X // 60, X // 15])
            if R.random() < .5:
                put(38, i, style & 0xFF, wide, 0, color())
            else:
                put(95, i, 0, 0, 0, 0, style | R.choice([0, 0x10000, 0x10000]), wide, 0, color(), 0, 0, 0)
        elif k < .7:
            put(39, i, R.choice([0, 0, 0, 0, 1, 2, 3]), color(), R.randrange(6))
        elif k < .97:
            tall = R.choice([1, -1, -1]) * max(1, R.randint(Y // 40, Y // 6))
            name = R.choice(FONTS).encode("utf-16le")
            put(82, i, tall, 0, R.choice([0, 0, 0, 900, 450, R.randint(-3600, 7200)]), 0, R.choice([0, 400, 400, 700, 600, 300, 900, 1000]),
                bytes([R.random() < .2, R.random() < .1, R.random() < .1, R.choice([0, 0, 1, 2, 177, 178]), 0, 0, 0, 0]), name + bytes(64 - len(name)), bytes(R.choice([0, 228])))
        else:
            put(R.choice([93, 94]), i, 0, 32, 0, 0, 0, bytes(8))
        slots[i] = 1
        if R.random() < .9:
            put(37, i)

    def text():
        kind, how = R.choice([83, 84, 84, 84]), R.choice([0, 0, 0, 0x100, 0x2000, 4])
        a = R.randrange(len(WORDS) - 1)
        s = WORDS[a:a + R.randint(1, R.choice([1, 8, 24]))]
        if R.random() < .05:
            s = s[:1] + R.choice(["\t", "\r\n", "\x07", "\0", "  ", "\U0001F600", "中"]) + s[1:]
        codes = s.encode("utf-16le")
        if kind == 83:
            codes = s.encode("latin-1", "replace")
        elif R.random() < .15:
            how |= 16
            codes = struct.pack(f"<{len(s)}H", *(R.choice([3, R.randint(1, 60), R.randint(1, 60)]) for _ in s)) if R.random() < .9 else codes
        n = len(codes) // (1 if kind == 83 and not how & 16 else 2)
        if how & 16 and kind == 83:
            codes = bytes([5, 0] * n)
        rest = b"" if how & 0x100 else struct.pack("<4i", *box())
        at = 56 + len(rest) + 4
        spread = R.random() < .6
        gaps = b"".join(struct.pack("<i", R.randint(0, X // 20)) + (struct.pack("<i", R.randint(-9, 9)) if how & 0x2000 else b"") for _ in range(n))
        body = codes + bytes(-len(codes) % 4)
        put(kind, 0, 0, 0, 0, 2, real(1, 1), *pt(), n, at, how, rest, at + len(body) if spread else 0, body, gaps if spread else b"")

    def small():
        s = R.choice(["Small", "text 5", "Ä", "x\0y"])
        how = R.choice([0x300, 0x100, 0x200, 0])
        codes = s.encode("utf-8" if how & 0x200 else "utf-16le")
        n = len(codes) // (1 if how & 0x200 else 2)
        put(108, *pt(), n, how, 2, real(1, 1), b"" if how & 0x100 else bytes(16), codes, bytes(20))

    def axes():
        k = R.random()
        if k < .4:
            m = (1, 0, 0, 1, R.randint(-X // 9, X // 9), R.randint(-Y // 9, Y // 9))
        elif k < .7:
            a = R.uniform(-.6, .6)
            m = (math.cos(a), math.sin(a), -math.sin(a), math.cos(a), R.randint(0, X // 9), 0)
        else:
            m = (R.uniform(.5, 1.5), 0, R.uniform(-.2, .2), R.uniform(.5, 1.5), 0, 0)
        if R.random() < .4:
            put(35, real(*m))
        else:
            put(36, real(*m), R.choice([1, 2, 3, 3, 2, 4, 1, 7]))

    def path():
        put(59)
        if R.random() < .7:
            put(27, *pt())
        for _ in range(R.randint(0, 5)):
            R.choice([lines, lines, many, lambda: put(54, *pt()), lambda: put(27, *pt()), lambda: put(61), arcs if R.random() < .3 else lines])()
            if R.random() < .04:
                axes()
        if R.random() < .5:
            put(61)
        put(60)
        put(R.choice([62, 63, 64, 64, 63, 67, 68]), *box())

    if R.random() < .8:
        put(17, R.choice([8, 8, 8, 7, 1, 2, 3, 4, 5, 6]))
        if R.random() < .9:
            put(9, X, Y * R.choice([1, 1, 1, -1]))
            put(11, *R.choice([(X, Y), (X, Y), (X // 2, Y), (X * 2, Y * 2)]))
        if R.random() < .3:
            put(10, R.randint(-X // 9, X // 9), R.randint(-Y // 9, Y // 9))
        if R.random() < .3:
            put(12, R.randint(-X // 9, X // 9), R.randint(-Y // 9, Y // 9))
    texts = R.random() < .6
    for _ in range(R.randint(2, 30)):
        k = R.random()
        if texts and k < .3:
            text() if R.random() < .93 else small()
        elif k < .45:
            things()
        elif k < .6:
            lines()
        elif k < .66:
            many()
        elif k < .76:
            arcs()
        elif k < .82:
            path()
        elif k < .85:
            put(27, *pt())
            put(54, *pt())
        elif k < .88:
            axes()
        elif k < .90:
            put(33)
            saved += 1
        elif k < .92 and saved:
            back = R.randint(1, saved)
            put(34, -back)
        elif k < .94:
            put(37, 0x80000000 | R.choice([0, 1, 2, 3, 4, 5, 6, 7, 8, 13]))
        elif k < .95 and slots:
            i = R.choice(list(slots))
            put(40, i)
            del slots[i]
        elif k < .96:
            put(76, *box(), *pt(), X // 5, Y // 5, R.choice([0xF00021, 0xAA0029, 0x42]), bytes(4 * 14))
        elif k < .985:
            R.choice([lambda: put(22, R.choice([0, 6, 2, 24, 8, 30])), lambda: put(24, color()), lambda: put(57, R.choice([1, 2])), lambda: put(58, R.choice([1, 4, 10])), lambda: put(115, R.choice([0, 1])),
                      lambda: put(18, 1), lambda: put(19, 1), lambda: put(20, 13), lambda: put(30, *box()), lambda: put(75, 0, 5), lambda: put(70, 4, b"abcd")])()
        elif R.random() < .3:
            put(R.choice([54, 200, 81]), *pt())
    put(14, 0, 16, 20)
    bounds = R.choice([(ox, oy, ox + X, oy + Y)] * 5 + [(ox, oy, ox + X, oy + Y // 40 + 1), (ox - X // 9, oy - Y // 9, ox + X, oy + Y)])
    body = b"".join(out)
    head = struct.pack("<II4i4iIIIIHHIIIiiii", 1, 108, *bounds, 0, 0, X * 26, Y * 26, 0x464D4520, 0x10000, 108 + len(body), len(out) + 1, 10, 0, 0, 0, 0, 1920, 1080, 508, 286) + bytes(20)
    return head + body


def carried(R, d, wmf=None):
    """An older metafile with this one in its comments. `wmf` is what it draws itself."""
    if wmf is None:
        wmf = struct.pack("<HHHIHIH", 1, 9, 0x300, 12, 0, 3, 0) + struct.pack("<IH", 3, 0)
    at = 22 if wmf[:4] == b"\xd7\xcd\xc6\x9a" else 0
    piece = R.choice([len(d), max(1, len(d) // 3), 8192])
    parts = [d[i:i + piece] for i in range(0, len(d), piece)]
    odd = R.random() < .03
    more, rest = b"", len(d)
    for p in parts:
        rest -= len(p)
        n = 34 + len(p)
        b = struct.pack("<HHIIIHIIII", 15, n, 0x43464D57, 1, 0x10000, 0, 0, len(parts) + odd, len(p), rest) + struct.pack("<I", len(d)) + p
        b += bytes(len(b) % 2)
        more += struct.pack("<IH", (len(b) + 6) // 2, 0x626) + b
    head = bytearray(wmf[at:at + 18])
    longest = max(struct.unpack_from("<I", head, 12)[0], (34 + piece + 11) // 2)
    struct.pack_into("<I", head, 6, struct.unpack_from("<I", head, 6)[0] + len(more) // 2)
    struct.pack_into("<I", head, 12, longest)
    return wmf[:at] + bytes(head) + more + wmf[at + 18:]
