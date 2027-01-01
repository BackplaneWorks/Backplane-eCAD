#!/usr/bin/env python3
"""Writes pkg/kicad_plot/src/shape_unicode_data.blood: what the HarfBuzz that KiCad comes with knows of each character.

shape_unicode_data.py LIBHARFBUZZ HARFBUZZ/src > pkg/kicad_plot/src/shape_unicode_data.blood

What the library does not tell is asked of a small program made from the source of the same version, which needs a C++ compiler.
"""
import ctypes as C, os, subprocess, sys, tempfile

hb = C.CDLL(sys.argv[1]); hb.hb_unicode_funcs_get_default.restype = C.c_void_p; U = C.c_void_p(hb.hb_unicode_funcs_get_default())
hb.hb_version_string.restype = C.c_char_p
TOP = 0x110000


def runs(ask, usual):
    out, start, was = [], 0, ask(0)
    for c in range(1, TOP + 1):
        now = ask(c) if c < TOP else None
        if now != was:
            if was != usual: out.append((start, c - 1, was))
            start, was = c, now
    return out


def parts(c):
    a, b, whole = C.c_uint32(), C.c_uint32(), C.c_uint32()
    if 0xAC00 <= c < 0xD7A4 or not hb.hb_unicode_decompose(U, c, C.byref(a), C.byref(b)): return None
    return a.value, b.value, int(bool(b.value and hb.hb_unicode_compose(U, a, b, C.byref(whole)) and whole.value == c))


def tags(script):
    n, none, got = C.c_uint(3), C.c_uint(0), (C.c_uint32 * 3)()
    hb.hb_ot_tags_from_script_and_language(script, None, C.byref(n), got, C.byref(none), None)
    return [got[i].to_bytes(4, 'big').decode() for i in range(n.value)]


ASK = r"""
#include "hb.hh"
#include "hb-unicode-emoji-table.hh"
enum { JOINING_TYPE_U, JOINING_TYPE_L, JOINING_TYPE_R, JOINING_TYPE_D, JOINING_TYPE_C = 3, JOINING_GROUP_ALAPH, JOINING_GROUP_DALATH_RISH, JOINING_TYPE_T = 7, JOINING_TYPE_X = 8 };
#include "hb-ot-shaper-arabic-table.hh"
#include <cstdio>
template <typename T> static void sets (const char *name, const T &table)
{
  for (const auto &s : table) for (const auto &l : s.ligatures) if (l.ligature)
  {
    unsigned n = sizeof (l.components) / sizeof (l.components[0]);
    printf ("%s %04x%04x%04x%04x\n", name, s.first, l.components[0], n > 1 ? l.components[n - 1] : 0, l.ligature);
  }
}
int main ()
{
  for (unsigned u = 0; u < 0x110000; u++) if (joining_type (u) != JOINING_TYPE_X) printf ("join %x %u\n", u, joining_type (u));
  for (unsigned u = 0; u < 0x110000; u++) if (_hb_emoji_is_Extended_Pictographic (u)) printf ("picture %x 1\n", u);
  for (const auto &r : shaping_table) printf ("form %04x%04x%04x%04x\n", r[0], r[1], r[2], r[3]);
  sets ("three", ligature_3_table); sets ("pair", ligature_table); sets ("marks", ligature_mark_table);
}
"""


def asked(source):
    with tempfile.TemporaryDirectory() as d:
        open(os.path.join(d, 'ask.cc'), 'w').write(ASK)
        subprocess.run(['c++', '-w', '-I', source, '-o', d + '/ask', d + '/ask.cc'], check=True)
        out = {}
        for line in subprocess.run([d + '/ask'], capture_output=True, text=True, check=True).stdout.split('\n'):
            if line: name, *rest = line.split(); out.setdefault(name, []).append(rest)
        return out


def numbers(rows, usual): known = {int(c, 16): int(v) for c, v in rows}; return runs(lambda c: known.get(c, usual), usual)


more = asked(sys.argv[2])
kinds = runs(lambda c: hb.hb_unicode_general_category(U, c), 2)
classes = runs(lambda c: hb.hb_unicode_combining_class(U, c), 0)
scripts = runs(lambda c: hb.hb_unicode_script(U, c), 0x5A7A7A7A)
names = sorted({s for _, _, s in scripts})
mirrors = [(c, hb.hb_unicode_mirroring(U, c)) for c in range(TOP) if hb.hb_unicode_mirroring(U, c) != c]
apart = [(c, *p) for c in range(TOP) if (p := parts(c))]


def const(name, about, rows, width):
    text = ''.join(rows); assert all(len(r) == width for r in rows)
    print(f'\n/// {about}\npriv const {name}: str = "{text}"')


print(f'/// What HarfBuzz {hb.hb_version_string().decode()} knows of each character. Written by test/parity/shape_unicode_data.py.\nnamespace kicad_plot')
const('KIND_RUNS', 'First and last character and the general category, by its number in HarfBuzz; those left out have none.', [f'{a:06x}{b:06x}{v:02x}' for a, b, v in kinds], 14)
const('CLASS_RUNS', 'First and last character and the combining class.', [f'{a:06x}{b:06x}{v:02x}' for a, b, v in classes], 14)
const('SCRIPT_RUNS', 'First and last character and the place of the script in SCRIPT_NAMES.', [f'{a:06x}{b:06x}{names.index(v):02x}' for a, b, v in scripts], 14)
const('SCRIPT_NAMES', 'The script, R when it runs to the left, L to the right or - when neither is its own, and up to three tags in fonts.',
      [s.to_bytes(4, 'big').decode() + {4: 'L', 5: 'R', 0: '-'}[hb.hb_script_get_horizontal_direction(s)] + ''.join(tags(s)).ljust(12, '.') for s in names], 17)
const('MIRROR_RUNS', 'A character and the one that is its mirror image.', [f'{a:06x}{a:06x}{b:06x}' for a, b in mirrors], 18)
const('SPLIT_RUNS', 'A character, the two it can be written as, and 1 when those make it again.', [f'{c:06x}{c:06x}{a:06x}{b:06x}{w}' for c, a, b, w in apart], 25)
back = sorted((a, b, c) for c, a, b, w in apart if w)
const('JOIN_RUNS', 'Two characters and the one they make.', [f'{a:06x}{b:06x}{c:06x}' for a, b, c in back], 18)
const('CHAIN_RUNS', 'First and last character and how it joins its neighbours: 0 not, 1 to the next, 2 to the one before, 3 both, 4 alaph, 5 dalath and rish, 7 seen through.',
      [f'{a:06x}{b:06x}{v:02x}' for a, b, v in numbers(more['join'], 8)], 14)
const('PICTURE_RUNS', 'First and last character of the emoji.', [f'{a:06x}{b:06x}' for a, b, _ in numbers(more['picture'], 0)], 12)
const('ARABIC_FORMS', 'The initial, medial, final and isolated form of the letters from U+0621 on.', [r[0] for r in more['form']], 16)
for name, key, about in ('ARABIC_THREES', 'three', 'of three letters'), ('ARABIC_PAIRS', 'pair', 'of two letters'), ('ARABIC_MARKS', 'marks', 'of two marks'):
    const(name, f'The ligatures {about}: those by their forms, 0 for no third, and what they become.', [r[0] for r in more[key]], 16)
