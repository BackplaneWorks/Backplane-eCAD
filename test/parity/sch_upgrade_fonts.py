#!/usr/bin/env python3
"""`sch upgrade` of sheets that embed their fonts, against kicad-cli.

KiCad drops the setting and the font files. Ours leaves such a sheet untouched and says what would be lost (exit 2),
and with --allow-data-loss writes what KiCad writes. KiCad's own downgrade packs the font for the cases that hold one.
usage: sch_upgrade_fonts.py OURS KICAD
"""
import os, subprocess, sys, tempfile
from pathlib import Path

OURS, KICAD = map(os.path.abspath, sys.argv[1:3])
ENV = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1")
ENV.setdefault("KICAD_STOCK_DATA_HOME", str(Path(KICAD).parent.parent / "share/kicad"))
SAID = "the setting to embed fonts"


def text(words, face, n):
    return f'(text "{words}" (exclude_from_sim no) (at {50 + n} 50 0) (effects (font {face} (size 1.27 1.27))) (uuid "00000000-0000-4000-8000-00000000000{n}"))'


def sheet(*items, version="20260306", fonts="yes", parts=""):
    return f"""(kicad_sch (version {version}) (generator "eeschema") (generator_version "10.0") (uuid "10000000-0000-4000-8000-000000000000") (paper "A4")
 (lib_symbols {parts}) {" ".join(items)} (embedded_fonts {fonts}))"""


PLAIN, FACE = text("plain", "", 1), text("face", '(face "DejaVu Sans")', 2)
PART = '(symbol "L:A" (exclude_from_sim no) (in_bom yes) (on_board yes) (property "Reference" "U" (at 0 0 0)) (property "Value" "A" (at 0 0 0)) (embedded_fonts yes))'


def run(cli, folder, src, project, *flags):
    folder.mkdir()
    f = folder / "a.kicad_sch"
    f.write_text(src)
    if project: (folder / "a.kicad_pro").write_text("{}\n")
    r = subprocess.run([cli, "sch", *flags, "a.kicad_sch"], cwd=folder, env=ENV, capture_output=True, text=True, timeout=120)
    return r.returncode, r.stdout, r.stderr, f.read_text()


def cases(root):
    yield "no text with a font", sheet(PLAIN), True
    yield "a font", sheet(PLAIN, FACE), True
    yield "a font, first format with the setting", sheet(PLAIN, FACE, version="20240620"), True
    yield "the newest format", sheet(PLAIN, FACE, version="20261130"), True
    yield "the setting is off", sheet(PLAIN, FACE, fonts="no"), False
    yield "only a symbol embeds", sheet(PLAIN, parts=PART, fonts="no"), False
    yield "a sheet and its symbol embed", sheet(PLAIN, FACE, parts=PART), True
    for target in ("10.0", "9.0"):
        d = root / f"made {target}"
        run(KICAD, d, sheet(PLAIN, FACE), False, "downgrade", "--target", target, "--force", "-o", "out")
        made = (d / "out/a.kicad_sch").read_text()
        assert '.ttf"' in made, "KiCad packed no font: is DejaVu Sans installed?"
        yield f"a font file packed by KiCad for {target}", made, True


with tempfile.TemporaryDirectory() as t:
    root, bad, count = Path(t), 0, 0
    for name, src, lost in cases(root):
        for project in (False, True):
            count += 1
            at = root / str(count)
            at.mkdir()
            force = ("--force",)
            k = run(KICAD, at / "k", src, project, "upgrade", *force)
            o = run(OURS, at / "o", src, project, "upgrade", *force)
            wrong = []
            if lost:
                if o[0] != 2 or o[3] != src or SAID not in o[2]: wrong.append(f"not refused: {o[:3]}")
                o = run(OURS, at / "o2", src, project, "upgrade", "--allow-data-loss", *force)
            if (k[0], k[1], k[3]) != (o[0], o[1], o[3]): wrong.append(f"KiCad {k[:3]}, ours {o[:3]}, file {'same' if k[3] == o[3] else 'differs'}")
            if wrong: bad += 1; print(f"DIFFERENT: {name}{', with a project' if project else ''}: {'; '.join(wrong)}"[:600])
print(f"{count - bad} of {count} same")
sys.exit(bad > 0)
