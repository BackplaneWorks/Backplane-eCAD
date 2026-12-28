"""OrCAD Capture designs for tests: takes a compound file apart and puts it together again with other streams, and
does the same with the records of a schematic page."""
import re, struct

MARK = bytes.fromhex("ffe45c39")
LONG = {9: 1, 66: 1, 67: 1, 68: 1, 69: 1, 82: 1, 91: 1, 2: 3, 6: 3, 12: 3, 23: 3, 31: 3, 65: 3, 77: 3, 13: 4, 33: 4, 34: 4, 35: 4, 64: 4, 75: 4, 76: 4, 24: 5}
PIN = re.compile(rb"\x1a(?:\0\0|\xff\xff)" + re.escape(MARK) + rb"\0{4}(..)", re.S)
FREE, END, FATS = 0xFFFFFFFF, 0xFFFFFFFE, 0xFFFFFFFD


def streams(d):
    """{path: bytes}, folders with None, in the order of the directory."""
    u32 = lambda at: struct.unpack_from("<I", d, at)[0]
    big = 1 << struct.unpack_from("<H", d, 30)[0]
    fat = []
    for i in range(min(109, u32(44))):
        fat += struct.unpack_from(f"<{big // 4}I", d, (u32(76 + 4 * i) + 1) * big)

    def chain(s):
        out = b""
        while s < 0xFFFFFFFA:
            out += d[(s + 1) * big:(s + 2) * big]
            s = fat[s]
        return out
    rows = chain(u32(48))
    rows = [rows[i:i + 128] for i in range(0, len(rows), 128)]
    mini = chain(u32(60))
    small = chain(struct.unpack_from("<I", rows[0], 116)[0])
    out = {}

    def walk(i, path):
        if i == FREE:
            return
        e = rows[i]
        left, right, child = struct.unpack_from("<3I", e, 68)
        walk(left, path)
        name = path + (e[:struct.unpack_from("<H", e, 64)[0] - 2].decode("utf-16le"),)
        start, size = struct.unpack_from("<IQ", e, 116)
        if e[66] == 2 and size < 4096:
            b = b""
            while start < 0xFFFFFFFA and len(b) < size:
                b += small[start * 64:start * 64 + 64]
                start = struct.unpack_from("<I", mini, start * 4)[0]
            out[name] = b[:size]
        elif e[66] == 2:
            out[name] = chain(start)[:size]
        else:
            out[name] = None
            walk(child, name)
        walk(right, path)
    walk(struct.unpack_from("<I", rows[0], 76)[0], ())
    return out


def compound(tree):
    """A compound file with these streams and folders."""
    names = [()] + list(tree)
    for n in list(names):
        for k in range(1, len(n)):
            if n[:k] not in names:
                names.append(n[:k])
    key = lambda n: (len(n[-1]), n[-1].upper())
    number = {n: i for i, n in enumerate(names)}
    sectors, fat, small, mini = [], [], b"", []

    def put(b):
        if not b:
            return END
        first = len(sectors)
        for i in range(0, len(b), 512):
            sectors.append(b[i:i + 512].ljust(512, b"\0"))
            fat.append(len(sectors))
        fat[-1] = END
        return first
    links, where = {n: [FREE, FREE, FREE] for n in names}, {}
    for n in names:
        kids = sorted((m for m in names if len(m) == len(n) + 1 and m[:-1] == n), key=key)

        def grow(l):
            if not l:
                return FREE
            m = len(l) // 2
            links[l[m]][0], links[l[m]][1] = grow(l[:m]), grow(l[m + 1:])
            return number[l[m]]
        links[n][2] = grow(kids)
        b = tree.get(n)
        if b is not None and len(b) >= 4096:
            where[n] = put(b), len(b)
        elif b:
            k = (len(b) + 63) // 64
            where[n] = len(mini), len(b)
            mini += [len(mini) + i + 1 for i in range(k - 1)] + [END]
            small += b.ljust(64 * k, b"\0")
        else:
            where[n] = (END if b is not None else 0), 0
    where[()] = put(small), len(small)
    minis = put(struct.pack(f"<{len(mini)}I", *mini).ljust((len(mini) * 4 + 511) // 512 * 512, b"\xff"))
    table = b""
    for n in names:
        text = (n[-1] if n else "Root Entry").encode("utf-16le") + b"\0\0"
        kind = 5 if not n else 1 if tree.get(n) is None else 2
        table += text.ljust(64, b"\0") + struct.pack("<HBB3I", len(text), kind, 1, *links[n]) + bytes(36) + struct.pack("<IQ", *where[n])
    while len(table) % 512:
        table += bytes(68) + struct.pack("<3I", FREE, FREE, FREE) + bytes(48)
    folder = put(table)
    count = 0
    while (len(fat) + count + 127) // 128 > count:
        count += 1
    first = len(fat)
    fat += [FATS] * count
    fat += [FREE] * (count * 128 - len(fat))
    head = bytes.fromhex("d0cf11e0a1b11ae1") + bytes(16) + struct.pack("<HHHHH6x", 0x3E, 3, 0xFFFE, 9, 6)
    head += struct.pack("<IIIIIIIII", 0, count, folder, 0, 4096, minis, (len(mini) * 4 + 511) // 512, END, 0)
    head += struct.pack("<109I", *([first + i for i in range(count)] + [FREE] * (109 - count)))
    return head + b"".join(sectors) + struct.pack(f"<{len(fat)}I", *fat)


def word(s): return struct.pack("<H", len(s)) + s + b"\0"


def record(kind, body, props=(), more=()):
    """One record. Its last length stops where the body starts, the first at the end, `more` in between."""
    n = LONG.get(kind, 2)
    tail = bytes([kind]) + struct.pack("<h", len(props) if props else 0) + b"".join(struct.pack("<2I", *p) for p in props) + MARK + bytes(4)
    ends = [len(body)] + list(more)
    ends = (ends + [ends[-1]] * n)[:n - 1] + [0]
    return b"".join(struct.pack("<BII", kind, 9 * (n - 1 - i) + len(tail) + ends[i], 0) for i in range(n)) + tail + body


def body_at(b, p):
    """Where the body of the record at p starts, and where the record ends."""
    n = LONG.get(b[p], 2)
    q = p + 9 * n + 1
    k = struct.unpack_from("<h", b, q)[0]
    q += 2 + 8 * max(k, 0) + 4
    return q + 4 + struct.unpack_from("<I", b, q)[0], p + 9 + struct.unpack_from("<I", b, p + 1)[0]


class Page:
    """The parts of a page: every list holds whole records."""
    LISTS = (("titles", 0), None, ("wires", 0), ("parts", 0), ("ports", 0), ("globals", 5), ("offpage", 5), ("ercs", 0), ("entries", 0), ("graphics", 0))

    def __init__(self, b):
        self.b = b
        q, end = body_at(b, 0)
        self.kind, self.intro = b[0], b[:q]
        u16 = lambda at: struct.unpack_from("<H", b, at)[0]
        n = u16(q)
        self.name = b[q + 2:q + 2 + n]
        q += n + 3
        n = u16(q)
        self.head = b[q:q + n + 3 + 156]
        q += n + 3 + 156
        for part in self.LISTS:
            if part is None:
                self.groups = [[], []]
                for g in range(2):
                    n, q = u16(q), q + 2
                    for _ in range(n):
                        at = q
                        q += 13 + u16(q + 13) + 3 + 16
                        if g:
                            q += 2 + 4 * u16(q)
                        self.groups[g].append(b[at:q])
                self.nets, n, q = [], u16(q), q + 2
                for _ in range(n):
                    k = u16(q)
                    self.nets.append((b[q + 2:q + 2 + k], struct.unpack_from("<I", b, q + 3 + k)[0]))
                    q += k + 7
                continue
            rows, n, q = [], u16(q), q + 2
            for _ in range(n):
                to = body_at(b, q)[1] + part[1]
                rows.append(b[q:to])
                q = to
            setattr(self, part[0], rows)
        self.rest = b[q:end]
        self.after = b[end:]

    def data(self):
        rows = lambda l: struct.pack("<H", len(l)) + b"".join(l)
        out = word(self.name) + self.head
        for part in self.LISTS:
            out += rows(getattr(self, part[0])) if part else rows(self.groups[0]) + rows(self.groups[1]) + rows([word(n) + struct.pack("<I", i) for n, i in self.nets])
        out += self.rest
        n = LONG.get(self.kind, 2)
        intro = bytearray(self.intro)
        by = len(out) - (body_at(self.b, 0)[1] - len(self.intro))
        for i in range(n - 1):
            at = 9 * i + 1
            struct.pack_into("<I", intro, at, struct.unpack_from("<I", intro, at)[0] + by)
        return bytes(intro) + out + self.after


class Occurrences:
    """The table of a design that says how often each folder is used, and what its nets and parts are called there."""
    def __init__(self, b):
        q = 9
        q += struct.unpack_from("<H", b, q)[0] + 3 + 7
        n, q = struct.unpack_from("<H", b, q)[0], q + 2
        for _ in range(n):
            q = self.header(b, q)[1] + 4
            q += struct.unpack_from("<H", b, q)[0] + 3
        self.intro = b[:q]
        self.root, q = self.scope(b, q)
        self.rest = b[q:]

    @staticmethod
    def header(b, q):
        """The bytes before a record's body, and where that starts."""
        at, k = q + 10, struct.unpack_from("<h", b, q + 10)[0]
        at += 2 + 8 * max(k, 0) + 4
        at += 4 + struct.unpack_from("<I", b, at)[0]
        return b[q:at], at

    def scope(self, b, q):
        u16 = lambda at: struct.unpack_from("<H", b, at)[0]
        nets, n, q = [], u16(q), q + 2
        for _ in range(n):
            _, q = self.header(b, q)
            k = u16(q + 4)
            nets.append((struct.unpack_from("<I", b, q)[0], b[q + 6:q + 6 + k]))
            q += k + 7
        from_ = q
        n, q = u16(q), q + 2
        for _ in range(n):
            q = self.header(b, q)[1] + 8
        n, q = struct.unpack_from("<I", b, q)[0], q + 4
        for _ in range(n):
            q = self.header(b, q)[1] + 8
        if b[q:q + 4] == MARK:
            q += 8 + struct.unpack_from("<I", b, q + 4)[0]
        between, parts, n, q = b[from_:q], [], u16(q), q + 2
        for _ in range(n):
            head, q = self.header(b, q)
            row = {"head": head, "id": struct.unpack_from("<2I", b, q), "mid": b[q + 8:q + 17]}
            q += 17
            for key in ("child", "ref"):
                k = u16(q)
                row[key], q = b[q + 2:q + 2 + k], q + 3 + k
            row["unit"], n2 = b[q:q + 4], u16(q + 4)
            at, q = q + 4, q + 6
            for _ in range(n2):
                q = self.header(b, q)[1] + 6
            row["pins"] = b[at:q]
            row["scope"], q = self.scope(b, q)
            parts.append(row)
        return {"nets": nets, "between": between, "parts": parts}, q

    @classmethod
    def pack(cls, s):
        plain = lambda kind: struct.pack("<BIIBH", kind, 11, 0, kind, 0) + MARK + bytes(4)
        out = struct.pack("<H", len(s["nets"])) + b"".join(plain(0x43) + struct.pack("<I", i) + word(n) for i, n in s["nets"])
        out += s["between"] + struct.pack("<H", len(s["parts"]))
        for p in s["parts"]:
            out += p["head"] + struct.pack("<2I", *p["id"]) + p["mid"] + word(p["child"]) + word(p["ref"]) + p["unit"] + p["pins"] + cls.pack(p["scope"])
        return out

    def data(self): return self.intro + self.pack(self.root) + self.rest


def empty_scope(): return {"nets": [], "between": bytes(6), "parts": []}


def block(r):
    """The number, reference and pins of a drawn block."""
    ends = [struct.unpack_from("<I", r, 1 + 9 * i)[0] + 9 * (i + 1) for i in range(3)]
    at = sorted(ends)[1]
    k = struct.unpack_from("<H", r, at)[0]
    pins = [r[m.end():m.end() + struct.unpack("<H", m.group(1))[0]] for m in PIN.finditer(r, 0, at)]
    return struct.unpack_from("<I", r, body_at(r, 0)[0] + 11)[0], r[at + 2:at + 2 + k], pins


def block_spots(r):
    """Where the pins of a drawn block are, in the order of their names."""
    ends = [struct.unpack_from("<I", r, 1 + 9 * i)[0] + 9 * (i + 1) for i in range(3)]
    q = sorted(ends)[1]
    q += struct.unpack_from("<H", r, q)[0] + 3 + 14
    n, q, out = struct.unpack_from("<H", r, q)[0], q + 2, {}
    for _ in range(n):
        a, end = body_at(r, q)
        k, x, y = struct.unpack_from("<3h", r, a)
        out[abs(k) - 1] = x, y
        q = end
    return out


def rename_pin(r, number, name):
    """The drawn block with another name for a pin: every length around the name changes with it."""
    ends = [struct.unpack_from("<I", r, 1 + 9 * i)[0] + 9 * (i + 1) for i in range(3)]
    m = list(PIN.finditer(r, 0, sorted(ends)[1]))[number]
    old = struct.unpack("<H", m.group(1))[0]
    at, by, out = m.end(), len(name) - old, bytearray(r)
    for i in range(at - 9):
        if r[i] in (0x0C, 0x18, 0x1A, 0x27) and r[i + 9] == r[i] and r[i + 5:i + 9] == bytes(4):
            n = struct.unpack_from("<I", r, i + 1)[0]
            if n < len(r) and i + 9 + n >= at + old:
                struct.pack_into("<I", out, i + 1, n + by)
    struct.pack_into("<H", out, m.start(1), len(name))
    return bytes(out[:at]) + name + bytes(out[at + old:])


def cache_items(b):
    """The four lists of the design's own library, each group as its name and its (source, stamp, record)."""
    u16 = lambda at: struct.unpack_from("<H", b, at)[0]
    q, out = 2, []
    for _ in range(4):
        n, q, groups = u16(q), q + 2, []
        for _ in range(n):
            name, q = b[q + 2:q + 2 + u16(q)], q + 3 + u16(q)
            n2, q, rows = u16(q), q + 2, []
            for _ in range(n2):
                source, q = b[q + 2:q + 2 + u16(q)], q + 3 + u16(q)
                end = body_at(b, q + 10)[1]
                rows.append((source, b[q:q + 8], b[q + 10:end]))
                q = end
            groups.append((name, rows))
        out.append(groups)
    return out


def cache_data(lists):
    out = b"\0\0"
    for groups in lists:
        out += struct.pack("<H", len(groups))
        for name, rows in groups:
            out += word(name) + struct.pack("<H", len(rows)) + b"".join(word(s) + t + bytes([r[0], 0]) + r for s, t, r in rows)
    return out


def stops(r):
    """The places in the body that the record's lengths point to, but for the body's start."""
    a = body_at(r, 0)[0]
    return a, [struct.unpack_from("<I", r, 1 + 9 * i)[0] + 9 * (i + 1) - a for i in range(LONG.get(r[0], 2) - 1)]
