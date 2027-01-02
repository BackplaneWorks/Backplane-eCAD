#!/usr/bin/env python3
"""Compares how lines of text are made into letters, ours with the HarfBuzz and FreeType that KiCad comes with.

shape_text.py PROBE KICAD_LIB_FOLDER [LANGUAGE ...]

PROBE is pkg/shape_probe. The fonts are those of this computer that fontconfig lists for a language. Compared are the letters, their
order, their widths, where they are put and the character each comes from. FONTS=3 takes so many fonts of each language, LINES=40 so many lines made up of its letters, SEED another choice.
LOCALES=ro_RO,tr_TR picks one of these languages for each line.
SUITE=harfbuzz/test/shape/data takes the fonts there instead, with the texts of HarfBuzz's own tests and LINES lines made up of each font's own characters.
"""
import ctypes as C, os, random, subprocess, sys, tempfile, unicodedata

PROBE, LIB, WANTED = os.path.abspath(sys.argv[1]), sys.argv[2], sys.argv[3:]
FONTS, LINES, SEED = (int(os.environ.get(k, d)) for k, d in (('FONTS', 3), ('LINES', 40), ('SEED', 1)))
LOCALES = os.environ.get('LOCALES', '').split(',')
POINTS = 1433  # KiCad's own size for plotted text
BLOCKS = {'en': [(0x41, 0x5A), (0x61, 0x7A), (0x20, 0x20)], 'marks': [(0x41, 0x5A), (0x61, 0x7A), (0x300, 0x36F)], 'vi': [(0x41, 0x5A), (0x61, 0x7A), (0x300, 0x303), (0x309, 0x309), (0x323, 0x323), (0x1EA0, 0x1EF9)],
          'ar': [(0x621, 0x65F), (0x670, 0x6D5), (0x20, 0x20)], 'he': [(0x591, 0x5F4), (0x20, 0x20)], 'syr': [(0x710, 0x74A)], 'dv': [(0x780, 0x7B1)], 'th': [(0xE01, 0xE4E)], 'lo': [(0xE81, 0xECD)],
          'hi': [(0x901, 0x94D), (0x958, 0x965)], 'bn': [(0x981, 0x9CD)], 'pa': [(0xA01, 0xA4D)], 'gu': [(0xA81, 0xACD)], 'or': [(0xB01, 0xB4D)], 'ta': [(0xB82, 0xBCD)], 'te': [(0xC01, 0xC4D)],
          'kn': [(0xC82, 0xCCD)], 'ml': [(0xD02, 0xD4D)], 'si': [(0xD82, 0xDDF)], 'km': [(0x1780, 0x17D3)], 'my': [(0x1000, 0x103E)], 'bo': [(0xF40, 0xFBC)], 'ko': [(0x1100, 0x1112), (0x1161, 0x1175), (0x11A8, 0x11C2), (0x1100, 0x11FF), (0xAC00, 0xAC80), (0x302E, 0x302F)], 'am': [(0x1200, 0x135A)]}


def library(name): return C.CDLL(os.path.join(LIB, next(f for f in sorted(os.listdir(LIB)) if f.startswith(name + '.so'))), mode=C.RTLD_GLOBAL)


class Info(C.Structure): _fields_ = [('g', C.c_uint32), ('mask', C.c_uint32), ('cluster', C.c_uint32), ('a', C.c_uint32), ('b', C.c_uint32)]
class Place(C.Structure): _fields_ = [(n, C.c_int32) for n in ('wide', 'tall', 'right', 'up', 'a')]


ft, hb = library('libfreetype'), library('libharfbuzz')
hb.hb_language_from_string.restype = hb.hb_buffer_create.restype = hb.hb_ft_font_create_referenced.restype = C.c_void_p
hb.hb_buffer_get_glyph_infos.restype, hb.hb_buffer_get_glyph_positions.restype = C.POINTER(Info), C.POINTER(Place)
core = C.c_void_p(); ft.FT_Init_FreeType(C.byref(core))


def theirs(path, lines, locales):
    face = C.c_void_p()
    if ft.FT_New_Face(core, path.encode(), C.c_long(0), C.byref(face)): return ['no font'] * len(lines)
    # As OUTLINE_FONT::SelectCharmap does.
    whole, signs = C.c_int(0x756E6963), C.c_int(0x73796D62)
    if ft.FT_Select_Charmap(face, whole) or not any(ft.FT_Get_Char_Index(face, C.c_ulong(ord(c))) for c in 'Aa0 '):
        if ft.FT_Select_Charmap(face, signs): ft.FT_Select_Charmap(face, whole)
    ft.FT_Set_Char_Size(face, C.c_long(0), C.c_long(POINTS), C.c_uint(1152), C.c_uint(0))
    font, out = C.c_void_p(hb.hb_ft_font_create_referenced(face)), []
    for text, locale in zip(lines, locales):
        b, n, raw = C.c_void_p(hb.hb_buffer_create()), C.c_uint(), text.encode()
        hb.hb_buffer_add_utf8(b, raw, -1, C.c_uint(0), -1); hb.hb_buffer_guess_segment_properties(b); hb.hb_buffer_set_language(b, C.c_void_p(hb.hb_language_from_string((locale or "c").encode(), -1))); hb.hb_shape(font, b, None, C.c_uint(0))
        where = {len(text[:k].encode()): k for k in range(len(text) + 1)}
        info, at = hb.hb_buffer_get_glyph_infos(b, C.byref(n)), hb.hb_buffer_get_glyph_positions(b, C.byref(n))
        out.append(' '.join(f'{info[i].g}:{at[i].wide}:{at[i].right}:{at[i].up}:{where[info[i].cluster]}' for i in range(n.value))); hb.hb_buffer_destroy(b)
    return out


# What tells how to write its neighbours, and signs of no script.
ODD = [0x200C, 0x200D, 0x34F, 0xFE0F, 0xFE00, 0x2044, 0x20, 0xA0, 0x2003, 0x2009, 0x202F, 0x2011, 0xAD, 0x28, 0x29, 0x31, 0x32, 0x661, 0x301, 0x323, 0x25CC, 0x2D, 0x41, 0x1F468, 0x1F3FD, 0x1F1E6, 0x3B1, 0x5D0, 0x627]


def made(language, pick):
    chars = [c for a, b in BLOCKS[language] for c in range(a, b + 1) if unicodedata.category(chr(c)) not in ('Cn', 'Cc')]
    return [''.join(chr(pick.choice(ODD if n % 3 == 2 and pick.random() < .35 else chars)) for _ in range(pick.randint(1, 9))) for n in range(LINES)]


def suite(top):
    """The fonts of HarfBuzz's tests, the texts tried with each and lines of each font's own characters."""
    texts = {}
    for folder, _, names in sorted(os.walk(top)):
        for name in names:
            if name.endswith(('.ttf', '.otf', '.ttc', '.otc')): texts.setdefault(os.path.join(folder, name), [])
            if not name.endswith('.tests'): continue
            for line in open(os.path.join(folder, name), encoding='utf-8', errors='replace'):
                part = line.strip().split(';')
                if len(part) > 2 and part[0][:1] not in '#@' and part[2].startswith('U+'):
                    text = [int(c.strip()[2:], 16) for c in part[2].split(',')]
                    if not any(c < 32 or 0xD800 <= c < 0xE000 or c > 0x10FFFF for c in text): texts.setdefault(os.path.normpath(os.path.join(folder, part[0])), []).append(''.join(map(chr, text)))
    ft.FT_Get_First_Char.restype = ft.FT_Get_Next_Char.restype = C.c_ulong
    for path in sorted(texts):
        face, g, pick = C.c_void_p(), C.c_uint(), random.Random(f'{SEED} {os.path.basename(path)}')
        if ft.FT_New_Face(core, path.encode(), C.c_long(0), C.byref(face)): continue
        chars, c = [], ft.FT_Get_First_Char(face, C.byref(g))
        while g.value and len(chars) < 20000:
            if c >= 32 and not 0xD800 <= c < 0xE000 and unicodedata.category(chr(c)) != 'Cc': chars.append(c)
            c = ft.FT_Get_Next_Char(face, C.c_ulong(c), C.byref(g))
        for n in range(LINES if chars else 0):
            near = chars
            if len(chars) > 300: k = pick.randrange(len(chars)); near = chars[max(0, k - 60):k + 60]
            texts[path].append(''.join(chr(pick.choice(ODD if n % 3 == 2 and pick.random() < .35 else near)) for _ in range(pick.randint(1, 9))))
        yield path, list(dict.fromkeys(texts[path]))


def main():
    total = 0; wrong = 0; left = 0
    groups = {}
    if 'SUITE' in os.environ:
        for path, lines in suite(os.environ['SUITE']):
            if not WANTED or any(w in path for w in WANTED): groups.setdefault(path.split('/')[-3], []).extend((path, t) for t in lines)
    for language in groups or WANTED or BLOCKS:
        cases = groups.get(language)
        if cases is None:
            found = subprocess.run(['fc-list', ':lang=' + {'marks': 'en'}.get(language, language), 'file'], capture_output=True, text=True).stdout.split('\n')
            fonts = sorted({f.rstrip(': ') for f in found if f.rstrip(': ').endswith(('.ttf', '.otf', '.ttc', '.otc'))}); pick = random.Random(f'{SEED} {language}'); pick.shuffle(fonts)
            cases = [(f, t) for f in fonts[:FONTS] for t in made(language, pick)]
        fonts = list(dict.fromkeys(a for a, _ in cases)); roll = random.Random(f'{SEED} {language} locales')
        locales = [roll.choice(LOCALES) for _ in cases]
        with tempfile.NamedTemporaryFile('w', suffix='.txt', dir=os.environ.get('BP_TMP')) as f:
            f.write(''.join(f'{a}\t{POINTS}\t{t}\t{l}\n' for (a, t), l in zip(cases, locales))); f.flush()
            subprocess.run([PROBE, f.name, f.name + '.out'], check=True); ours = open(f.name + '.out').read().split('\n')[:-1]; os.remove(f.name + '.out')
        want = [w for a in fonts for w in theirs(a, [t for b, t in cases if b == a], [l for (b, _), l in zip(cases, locales) if b == a])]
        assert len(ours) == len(want) == len(cases), (language, len(ours), len(cases))
        bad = [(c, o, w) for c, o, w in zip(cases, ours, want) if o != w and o != '?']; gone = ours.count('?')
        print(f'{language}: {len(cases) - len(bad) - gone} of {len(cases)} the same, {gone} left to KiCad, {len(bad)} differ', flush=True)
        for (a, t), o, w in [(c, o, w) for c, o, w in zip(cases, ours, want) if o == '?'][:int(os.environ.get("LEFT", 0))] + bad[:int(os.environ.get('SHOW', 2))]: print('  ', os.path.basename(a), [f'{ord(c):04X}' for c in t], '\n      KiCad', w, '\n      ours ', o)
        total += len(cases); wrong += len(bad); left += gone
    print(f'{total - wrong - left} of {total} the same, {left} left to KiCad, {wrong} differ'); sys.exit(bool(wrong))


if __name__ == "__main__": main()
