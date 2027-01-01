#!/usr/bin/env python3
"""Compares how lines of text are made into letters, ours with the HarfBuzz and FreeType that KiCad comes with.

shape_text.py PROBE KICAD_LIB_FOLDER [LANGUAGE ...]

PROBE is pkg/shape_probe. The fonts are those of this computer that fontconfig lists for a language. Compared are the letters, their
order, their widths, where they are put and the character each comes from. FONTS=3 takes so many fonts of each language, LINES=40 so many lines made up of its letters, SEED another choice.
"""
import ctypes as C, os, random, subprocess, sys, tempfile, unicodedata

PROBE, LIB, WANTED = os.path.abspath(sys.argv[1]), sys.argv[2], sys.argv[3:]
FONTS, LINES, SEED = (int(os.environ.get(k, d)) for k, d in (('FONTS', 3), ('LINES', 40), ('SEED', 1)))
POINTS = 1433  # KiCad's own size for plotted text
BLOCKS = {'en': [(0x41, 0x5A), (0x61, 0x7A), (0x20, 0x20)], 'marks': [(0x41, 0x5A), (0x61, 0x7A), (0x300, 0x36F)], 'vi': [(0x41, 0x5A), (0x61, 0x7A), (0x300, 0x303), (0x309, 0x309), (0x323, 0x323), (0x1EA0, 0x1EF9)],
          'ar': [(0x621, 0x65F), (0x670, 0x6D5), (0x20, 0x20)], 'he': [(0x591, 0x5F4), (0x20, 0x20)], 'syr': [(0x710, 0x74A)], 'dv': [(0x780, 0x7B1)], 'th': [(0xE01, 0xE4E)], 'lo': [(0xE81, 0xECD)],
          'hi': [(0x901, 0x94D), (0x958, 0x965)], 'bn': [(0x981, 0x9CD)], 'pa': [(0xA01, 0xA4D)], 'gu': [(0xA81, 0xACD)], 'or': [(0xB01, 0xB4D)], 'ta': [(0xB82, 0xBCD)], 'te': [(0xC01, 0xC4D)],
          'kn': [(0xC82, 0xCCD)], 'ml': [(0xD02, 0xD4D)], 'si': [(0xD82, 0xDDF)], 'km': [(0x1780, 0x17D3)], 'my': [(0x1000, 0x103E)], 'bo': [(0xF40, 0xFBC)], 'ko': [(0x1100, 0x1112), (0x1161, 0x1175), (0x11A8, 0x11C2), (0x1100, 0x11FF), (0xAC00, 0xAC80), (0x302E, 0x302F)], 'am': [(0x1200, 0x135A)]}


def library(name): return C.CDLL(os.path.join(LIB, next(f for f in sorted(os.listdir(LIB)) if f.startswith(name + '.so'))), mode=C.RTLD_GLOBAL)


class Info(C.Structure): _fields_ = [('g', C.c_uint32), ('mask', C.c_uint32), ('cluster', C.c_uint32), ('a', C.c_uint32), ('b', C.c_uint32)]
class Place(C.Structure): _fields_ = [(n, C.c_int32) for n in ('wide', 'tall', 'right', 'up', 'a')]


ft, hb = library('libfreetype'), library('libharfbuzz')
hb.hb_buffer_create.restype = hb.hb_ft_font_create_referenced.restype = C.c_void_p
hb.hb_buffer_get_glyph_infos.restype, hb.hb_buffer_get_glyph_positions.restype = C.POINTER(Info), C.POINTER(Place)
core = C.c_void_p(); ft.FT_Init_FreeType(C.byref(core))


def theirs(path, lines):
    face = C.c_void_p()
    if ft.FT_New_Face(core, path.encode(), C.c_long(0), C.byref(face)): return ['no font'] * len(lines)
    ft.FT_Set_Char_Size(face, C.c_long(0), C.c_long(POINTS), C.c_uint(1152), C.c_uint(0))
    font, out = C.c_void_p(hb.hb_ft_font_create_referenced(face)), []
    for text in lines:
        b, n, raw = C.c_void_p(hb.hb_buffer_create()), C.c_uint(), text.encode()
        hb.hb_buffer_add_utf8(b, raw, -1, C.c_uint(0), -1); hb.hb_buffer_guess_segment_properties(b); hb.hb_shape(font, b, None, C.c_uint(0))
        where = {len(text[:k].encode()): k for k in range(len(text) + 1)}
        info, at = hb.hb_buffer_get_glyph_infos(b, C.byref(n)), hb.hb_buffer_get_glyph_positions(b, C.byref(n))
        out.append(' '.join(f'{info[i].g}:{at[i].wide}:{at[i].right}:{at[i].up}:{where[info[i].cluster]}' for i in range(n.value))); hb.hb_buffer_destroy(b)
    return out


# What tells how to write its neighbours, and signs of no script.
ODD = [0x200C, 0x200D, 0x34F, 0xFE0F, 0xFE00, 0x2044, 0x20, 0xA0, 0x2003, 0x2009, 0x202F, 0x2011, 0xAD, 0x28, 0x29, 0x31, 0x32, 0x661, 0x301, 0x323, 0x25CC, 0x2D, 0x41, 0x1F468, 0x1F3FD, 0x1F1E6, 0x3B1, 0x5D0, 0x627]


def made(language, pick):
    chars = [c for a, b in BLOCKS[language] for c in range(a, b + 1) if unicodedata.category(chr(c)) not in ('Cn', 'Cc')]
    return [''.join(chr(pick.choice(ODD if n % 3 == 2 and pick.random() < .35 else chars)) for _ in range(pick.randint(1, 9))) for n in range(LINES)]


def main():
    total = 0; wrong = 0; left = 0
    for language in WANTED or BLOCKS:
        found = subprocess.run(['fc-list', ':lang=' + {'marks': 'en'}.get(language, language), 'file'], capture_output=True, text=True).stdout.split('\n')
        fonts = sorted({f.rstrip(': ') for f in found if f.rstrip(': ').endswith(('.ttf', '.otf', '.ttc', '.otc'))}); pick = random.Random(f'{SEED} {language}'); pick.shuffle(fonts)
        cases = [(f, t) for f in fonts[:FONTS] for t in made(language, pick)]
        with tempfile.NamedTemporaryFile('w', suffix='.txt', dir=os.environ.get('BP_TMP')) as f:
            f.write(''.join(f'{a}\t{POINTS}\t{t}\n' for a, t in cases)); f.flush()
            subprocess.run([PROBE, f.name, f.name + '.out'], check=True); ours = open(f.name + '.out').read().split('\n')[:-1]; os.remove(f.name + '.out')
        want = [w for a in fonts[:FONTS] for w in theirs(a, [t for b, t in cases if b == a])]
        assert len(ours) == len(want) == len(cases), (language, len(ours), len(cases))
        bad = [(c, o, w) for c, o, w in zip(cases, ours, want) if o != w and o != '?']; gone = ours.count('?')
        print(f'{language}: {len(cases) - len(bad) - gone} of {len(cases)} the same, {gone} left to KiCad, {len(bad)} differ', flush=True)
        for (a, t), o, w in [(c, o, "") for c, o in zip(cases, ours) if o == "?"][:int(os.environ.get("LEFT", 0))] + bad[:int(os.environ.get('SHOW', 2))]: print('  ', os.path.basename(a), [f'{ord(c):04X}' for c in t], '\n      KiCad', w, '\n      ours ', o)
        total += len(cases); wrong += len(bad); left += gone
    print(f'{total - wrong - left} of {total} the same, {left} left to KiCad, {wrong} differ'); sys.exit(bool(wrong))


main()
