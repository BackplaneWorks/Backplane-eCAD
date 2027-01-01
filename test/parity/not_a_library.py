#!/usr/bin/env python3
"""sym/fp upgrade of things that are no library of the kind asked for, against kicad-cli: exit code, messages, files.

    not_a_library.py OURS KICAD [--show]

Empty files, plain words, boards and sheets of KiCad, folders and missing files, under the ending of every kind of library
KiCad knows, in place, with -o and with -o to a name with an ending. The time of day is left out. The bridge is off.
Not among them: a folder named like an Eagle library, where KiCad adds what its system says of every try to read it."""
import collections, concurrent.futures as cf, os, re, subprocess, sys, tempfile
from pathlib import Path

OURS, KICAD = map(os.path.abspath, [a for a in sys.argv[1:] if a != "--show"][:2])
SHOW = "--show" in sys.argv
CLOCK = re.compile(r"^\d{1,2}:\d\d:\d\d(?:[ \u202f][AP]M)?: ", re.M)
ENDINGS = """lbr schlib pcblib intlib olb txt kicad_sym kicad_mod lib dcm mod emp elibz elibz2 epro epro2 json zip asc pcb psl lia cpa
fp lmk kicad_dbl kicad_httplib dra xml brd csa cml ssl pretty SchLib LBR""".split() + [""]
TEXTS = {
    "empty": b"",
    "short": b"hi\n",
    "words": b"hello there\nthis is no library\n",
    "table": b'(sym_lib_table\n  (version 7)\n  (lib (name "a")(type "KiCad")(uri "a.kicad_sym")(options "")(descr ""))\n)\n',
    "old": b"EESchema-LIBRARY Version 2.4\n#encoding utf-8\n#\n#End Library\n",
    "eagle": b'<?xml version="1.0" encoding="utf-8"?>\n<!DOCTYPE eagle SYSTEM "eagle.dtd">\n<eagle version="6.5.0">\n<drawing><layers/><library/></drawing>\n</eagle>\n',
    "torn": b'<?xml version="1.0" encoding="utf-8"?>\n<!DOCTYPE eagle SYSTEM "eagle.dtd">\n<eagle version="6.5.0">\n<drawing><layers><library/></drawing>\n</eagle>\n',
    "board": b'(kicad_pcb (version 20241229) (generator "pcbnew") (generator_version "9.0") (layers (0 "F.Cu" signal) (2 "B.Cu" signal)))\n',
    "sheet": b'(kicad_sch (version 20250114) (generator "eeschema") (generator_version "9.0") (uuid "00000000-0000-4000-8000-000000000001") (paper "A4") (lib_symbols))\n',
}


def made(folder):
    for name, data in TEXTS.items():
        for e in ENDINGS:
            Path(folder, name + "." + e if e else name).write_bytes(data)
    for name in ("bare", "bare.pretty", "notes", "notes.pretty"):
        Path(folder, name).mkdir()
        if name.startswith("notes"):
            Path(folder, name, "a.txt").write_text("hi\n")
    return sorted(os.listdir(folder)) + ["missing", "missing.lbr", "missing.asc", "missing.mod", "missing.pretty", "missing.kicad_sym"]


def run(cli, kind, name, out):
    with tempfile.TemporaryDirectory() as d:
        lib, home = Path(d, "in"), Path(d, "home")
        lib.mkdir(), home.mkdir()
        made(lib)
        env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home / "cfg"), BLOOD_KICAD_NO_BRIDGE="1")
        args = [cli, kind, "upgrade", *(["-o", f"{d}/{out}"] if out else []), f"{d}/in/{name}"]
        r = subprocess.run(args, capture_output=True, text=True, errors="replace", env=env, cwd=home, timeout=60)
        clean = lambda t: CLOCK.sub("", t.replace(d, "~"))
        to = Path(d, out or "out")
        left = "no output" if not to.exists() else sorted(p.name for p in to.iterdir()) if to.is_dir() else to.read_text(errors="replace")
        now = lib / name
        kept = not now.is_file() or now.read_bytes() == TEXTS.get(name.split(".")[0])
        return r.returncode, clean(r.stdout), clean(r.stderr), left, "" if kept else "library changed"


def one(job):
    try:
        return job, run(KICAD, *job), run(OURS, *job)
    except subprocess.TimeoutExpired as e:
        return job, "timeout", e.cmd[0]


with tempfile.TemporaryDirectory() as d:
    names = made(d)
jobs = [(k, n, o) for k in ("sym", "fp") for n in names for o in ("out", "", "out.pretty" if k == "fp" else "out.kicad_sym")]
with cf.ThreadPoolExecutor(int(os.environ.get("JOBS", "8"))) as pool:
    rows = list(pool.map(one, jobs))
same = sum(a == b for _, a, b in rows)
groups = collections.defaultdict(list)
for (kind, name, out), a, b in rows:
    if SHOW or a != b:
        groups[kind, out, str(a), "same" if a == b else str(b)].append(name)
for (kind, out, a, b), found in groups.items():
    print(f"{kind} {'-o ' + out if out else 'in place'}: {' '.join(found)}\n    KiCad {a[:300]}\n    ours  {b[:300]}")
print(f"{same} same of {len(rows)}")
sys.exit(same != len(rows))
