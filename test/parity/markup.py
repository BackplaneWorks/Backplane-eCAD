#!/usr/bin/env python3
"""XML as the Eagle importers read it, against expat, which KiCad uses: the elements with their texts, or the fault with its line, column and byte.

    markup.py PROBE [COUNT] [SEED]

PROBE is pkg/markup_probe. Every case is a small document or one of KiCad's Eagle files with something in it changed. Expat is the one in Python, and gets the
documents in pieces of 1,024 bytes as from wxWidgets, whose way to keep texts is repeated here."""
import json, os, random, re, struct, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from xml.parsers import expat

PROBE, COUNT, SEED = os.path.abspath(sys.argv[1]), int((sys.argv + ["40000"])[2]), int((sys.argv + ["", "1"])[3])
ROOT = Path(__file__).resolve().parents[2]
SRC = next((p for p in (Path(os.environ.get("KICAD_SRC", "/nonexistent")), ROOT / ".ref/Backplane_KiCad") if p.is_dir()), None)
R = random.Random(SEED)
HEAD = b'<?xml version="1.0" encoding="utf-8"?>\n<!DOCTYPE eagle SYSTEM "eagle.dtd">\n'
SEEDS = [
    HEAD + b'<eagle version="6">\n<a x=\'1\' y="&quot;&#956;&#x41;\nb\tc"><!-- <c> \xe4\xb8\xad -->\n  text &amp; more<b/>later</a>\n<description>&lt;b&gt;R&lt;/b&gt;\n\n  two</description><![CDATA[ a ]] > ]]>\n</eagle>\n<!-- end -->\n',
    HEAD + b"<a>\r\n\r\n  one\r\ntwo <![CDATA[\r\nx]y]]> more<?pi some thing?> and</a>\r\n",
    b'<?xml version="1.0"?>\n<!DOCTYPE eagle PUBLIC "-//A//B" "eagle.dtd">\n<a b="&foo;x">&bar;y&#0;</a>',
    b'<?xml version="1.0" standalone="yes"?><!DOCTYPE e SYSTEM "e"><a b="&foo;"/>', b'<!DOCTYPE e><a>&foo;</a>',
    b'<?xml version="1.0" encoding="iso-8859-1"?><a b="\xe4">\xf6\xdf<\xfc/></a>', b'<?xml version="1.0" encoding="us-ascii"?><a b="1">x</a>',
    b'<a b="&foo;" c="&#0;">&foo;</a>', b'<?xml version = "1.0"  encoding=\'UTF-8\' standalone="no" ?><a/>', "\ufeff<?xml version=\"1.0\" encoding=\"utf-16\"?><a b=\"\u00e4\">\u4e2d \U0001f600</a>".encode("utf-16-le"),
    b'\xef\xbb\xbf<?xml version="1.0"?>\n<a/>\n', b"<a>" + b" " * 1500 + b"x" + b" " * 1500 + b"<b/></a>", b"<a>" * 60 + b"</a>" * 60,
    '<\u00e9l\u00e9ment \u03b1\u00b7="1">\u0e01\ufffd\U0001f600</\u00e9l\u00e9ment>'.encode(),
]
BITS = [b"<", b">", b'"', b"'", b"&", b"/", b"=", b" ", b"\n", b"\r", b"\r\n", b"\t", b"\0", b"\x01", b"\xff", b"\xc3", b"\xc3\xa9", b"\xe4\xb8\xad", b"\xed\xa0\x80", b"\xef\xbf\xbf", b"\xf0\x9f\x98\x80", b"]]>",
        b"]", b"[", b"<!--", b"-->", b"--", b"<![CDATA[", b"<!", b"<?", b"?>", b"<?xml version=\"1.0\"?>", b"<?XML a?>", b"&foo;", b"&#65;", b"&#x;", b"&#xD800;", b"&#1;", b"&#x110000;", b"&#99999999999;", b"%a;", b"%", b"#", b"(", b")",
        b")*", b"a*", b"1", b"1+", b"|", b",", b"SYSTEM", b"PUBLIC", b"<!DOCTYPE a>", b"<!ELEMENT a ANY>", b"</a>", b"</", b"/>", b"<b/>", b"x y", b' x="1"', b' x="1"', b".", b"-", b":", b";", b"standalone=\"yes\"", b"\x7f", b"\xc2\x80", b"   "]


def harm(d):
    for _ in range(R.choice((1, 1, 1, 2, 3))):
        i = R.randrange(len(d) + 1)
        k = R.randrange(6)
        if k == 0: d = d[:i]
        elif k == 1: d = d[:i] + d[i + R.choice((1, 2, 5, 20)):]
        elif k == 2: d = d[:i] + d[max(0, i - R.choice((1, 5, 30))):]
        elif k == 3 and i < len(d): d = d[:i] + bytes([R.randrange(256)]) + d[i + 1:]
        else: d = d[:i] + R.choice(BITS) + d[i:]
    return d


def theirs(d):
    p = expat.ParserCreate()
    p.buffer_text = False
    top, open_ = [], []
    state = {"now": None}

    def start(name, attrs):
        state["now"] = None
        e = [name, p.CurrentLineNumber, [], [list(a) for a in zip(attrs[::2], attrs[1::2])], []]
        (open_[-1][4] if open_ else top).append(e)
        open_.append(e)

    def end(name):
        state["now"] = None
        open_.pop()

    def text(s):
        if state["now"] is None:
            if not s.strip(" \t\r\n") or not open_: return
            state["now"] = [""]
            open_[-1][2].append(state["now"])
        state["now"][0] += s

    def cdata():
        state["now"] = [""]
        open_[-1][2].append(state["now"])

    def other(*_): state["now"] = None
    p.ordered_attributes = True
    p.StartElementHandler, p.EndElementHandler, p.CharacterDataHandler = start, end, text
    p.StartCdataSectionHandler, p.CommentHandler, p.ProcessingInstructionHandler = cdata, other, other
    try:
        for i in range(0, len(d) + 1, 1024): p.Parse(d[i:i + 1024], i + 1024 > len(d))
    except (LookupError, ValueError):
        return None
    except expat.ExpatError as e:
        return {"said": f"XML:{expat.ErrorString(e.code)}|{p.ErrorLineNumber}", "at": [p.ErrorLineNumber, p.ErrorColumnNumber, p.ErrorByteIndex]}
    def plain(e): return [e[0], e[1], e[2][0][0] if e[2] else "", e[3], [plain(k) for k in e[4]]]
    return plain(top[0])


def chunk(cases):
    with tempfile.NamedTemporaryFile() as f:
        for d in cases: f.write(struct.pack("<I", len(d)) + d)
        f.flush()
        return [json.loads(x) for x in subprocess.run([PROBE, f.name], capture_output=True, text=True, timeout=300).stdout.split("\n")[:-1]]


cases = [*SEEDS]
files = [p for p in (SRC / "qa/data").rglob("*") if p.is_file() and p.suffix.lower() in (".brd", ".sch", ".lbr") and p.stat().st_size < 120000 and b"<eagle" in p.read_bytes()[:400]] if SRC else []
cases += [p.read_bytes() for p in files]
while len(cases) < COUNT: cases.append(harm(R.choice(SEEDS)))
for p in files: cases += [harm(p.read_bytes()) for _ in range(40)]
parts = [cases[i:i + 500] for i in range(0, len(cases), 500)]
with ThreadPoolExecutor(4) as pool: ours = [x for part in pool.map(chunk, parts) for x in part]
assert len(ours) == len(cases), (len(ours), len(cases))
bad = left = faults = 0
for d, a in zip(cases, ours):
    b = theirs(d)
    if b is None or isinstance(a, dict) and a["said"].startswith("\0"):
        left += 1
        bad += not (isinstance(a, dict) and a["said"].startswith("\0"))
        continue
    faults += isinstance(b, dict)
    # A byte is counted in the file as it is, and here in UTF-8.
    if isinstance(b, dict) and isinstance(a, dict) and re.search(rb"8859|utf-16|us-ascii|1252", d[:80], re.I) or d[:2] in (b"\xff\xfe", b"\xfe\xff") or b"\0" in d[:2]:
        a, b = ((x["said"], x["at"][:2]) if isinstance(x, dict) else x for x in (a, b))
    if a != b:
        bad += 1
        if bad <= 12: print("DIFF", d[:300] if len(d) < 2000 else f"{len(d)} bytes", "\n  ours ", str(a)[:300], "\n  expat", str(b)[:300])
print(f"{len(cases) - bad - left} of {len(cases)} the same, {faults} of them faults, {left} left to KiCad")
sys.exit(bad > 0)
