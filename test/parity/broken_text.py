#!/usr/bin/env python3
"""Boards and schematics with bytes that are not UTF-8, in each kind of text in turn, against KiCad.

usage: broken_text.py CLI FILE...
Puts a byte that is not UTF-8 into one text of FILE for each place such a text can have, and compares what
`upgrade --force` writes, the drawing, the netlist of a schematic, and the exit codes. LEFT is a file we give no answer
for, which goes to KiCad.
"""
import os, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor

KICAD = os.environ.get("KICAD_CLI", os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli"))
TOKEN = re.compile(rb'"(?:[^"\\]|\\.)*"|[()]|[^\s()"]+')
UUID = re.compile(rb"[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}")

def places(data):
    """The first quoted text of each kind: the lists it is in, and which of their items it is."""
    seen, stack = {}, []
    for m in TOKEN.finditer(data):
        t = m[0]
        if t == b"(": stack.append([None, 0])
        elif t == b")": stack.pop()
        elif stack:
            if stack[-1][0] is None: stack[-1][0] = t
            else: stack[-1][1] += 1
            if t[:1] == b'"' and len(t) > 2:
                seen.setdefault((b"/".join(s[0] or b"" for s in stack[-3:]), min(stack[-1][1], 3)), m.span())
    return seen

def run(exe, kind, name, data, d):
    os.makedirs(d); f = os.path.join(d, name); open(f, "wb").write(data)
    env = {**os.environ, "BLOOD_KICAD_NO_BRIDGE": "1"}
    codes, files = [], []
    draw = [["pcb", "export", "svg", "--mode-single", "--layers", "F.Cu,B.Cu,F.SilkS,F.Fab,Cmts.User,Dwgs.User", "-o", "o.svg", name]]
    if kind == "sch": draw = [["sch", "export", "svg", "-o", ".", name], ["sch", "export", "netlist", "-o", "o.net", name]]
    for cmd in (*draw, [kind, "upgrade", "--force", name]):
        codes.append(subprocess.run([exe, *cmd], cwd=d, env=env, capture_output=True, timeout=120).returncode)
    for n in sorted(os.listdir(d)):
        text = UUID.sub(b"U", open(os.path.join(d, n), "rb").read()).replace(os.path.realpath(d).encode(), b"")
        text = re.sub(rb'\(date "[^"]*"\)|\(tool "[^"]*"\)|<desc>.*?</desc>|<title>.*?</title>', b"", text)
        # The order of a schematic's drawing is not what this looks at.
        files.append((n, text.split(b"\n") if n in ("o.net", "o.svg") else sorted(text.split(b"\n"))))
    return codes, files

# Files that differ in the same way when the text is just empty: nothing about how it is read.
KNOWN = {
    ("words.kicad_pcb", "title_block/title#1"): "a text that names a variable by another variable, which is empty",
    (".kicad_sch", "kicad_sch/text#1"): "SVG has an unseen element for an empty text",
    ("cells.kicad_sch", "symbol/property#2"): "upgrade keeps an empty field of a library symbol",
}

def one(t):
    cli, path, (where, n), (a, b), data, root = t
    kind, name = path[-3:], "x.kicad_" + path[-3:]
    broken = data if n < 0 else data[:a] + b'"q\xe9' + data[a + 1:b] + data[b:]
    d = tempfile.mkdtemp(dir=root)
    k, o = run(KICAD, kind, name, broken, d + "/k"), run(cli, kind, name, broken, d + "/o")
    shutil.rmtree(d)
    what, why = "SAME", ""
    if all(c == 2 for c in o[0]) and k[0] != o[0]: what = "LEFT"
    elif k[0] != o[0]: what, why = "DIFF", f"exit {k[0]} != {o[0]}"
    elif k[1] != o[1]:
        what, why = "DIFF", f"files {[f for f, _ in k[1]]} != {[f for f, _ in o[1]]}"
        for (f, x), (_, y) in zip(k[1], o[1]):
            if x != y: why = f"{f}: {next((v for v in x if v not in y), b'')[:90]!r} != {next((v for v in y if v not in x), b'')[:90]!r}"
    if what == "DIFF":
        for (f, w), reason in KNOWN.items():
            if os.path.basename(path).endswith(f) and f"{where.decode()}#{n}".endswith(w): what, why = "KNOWN", reason
    return f"{what} {os.path.basename(path)} {where.decode()}#{"whole" if n < 0 else n} {data[a:b][:30]!r} {why}"

TITLES = b'(title_block (title "t ~1") (date "d ~2") (rev "r ~3") (company "c ~4") (comment 1 "one ~5") (comment 9 "nine ~6"))'

if __name__ == "__main__":
    jobs = []
    with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as root:
        for path in sys.argv[2:]:
            # Netlists outside a git repository keep these where KiCad says "no hash", whatever the bytes.
            data = open(path, "rb").read().replace(b"${VCS", b"${XCS")
            if b"(title_block" in data and b"(company" not in data: data = data.replace(b"(title_block", b"(title_block " + TITLES[TITLES.index(b"(date"):-1], 1)
            if b"(title_block" not in data: data = data.replace(b'(paper "A4")', b'(paper "A4") ' + TITLES, 1)
            jobs += [(os.path.abspath(sys.argv[1]), path, w, s, data, root) for w, s in [((b"", -1), (0, 0)), *places(data).items()]]
        with ThreadPoolExecutor(int(os.environ.get("P", "6"))) as pool: got = list(pool.map(one, jobs))
    for g in got:
        if g.startswith(("DIFF", "KNOWN")) or "-v" in os.environ.get("ARGS", ""): print(g)
    bad = sum(g.startswith("DIFF") for g in got)
    left = sum(g.startswith("LEFT") for g in got)
    known = sum(g.startswith("KNOWN") for g in got)
    print(f"{len(got) - bad - left - known} of {len(got)} the same, {left} left to KiCad, {known} known, {bad} different")
    sys.exit(bad > 0)
