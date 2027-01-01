#!/usr/bin/env python3
"""Writes pkg/kicad_plot/src/shape_unicode_data.blood: what the HarfBuzz that KiCad comes with knows of each character.

shape_unicode_data.py LIBHARFBUZZ HARFBUZZ/src > pkg/kicad_plot/src/shape_unicode_data.blood

What the library does not tell is asked of a small program made from the source of the same version, which needs a C++ compiler.
"""
import ctypes as C, os, re, subprocess, sys, tempfile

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
#include "hb-ot-shaper-arabic-pua.hh"
#include "hb-ot-shaper-indic-table.cc"
#include "hb-ot-shaper-use-machine.hh"
#include "hb-ot-shaper-use-table.hh"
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
  for (unsigned u = 0; u < 0x10000; u++) { if (unsigned v = _hb_arabic_pua_simp_map (u)) printf ("simple %06x%04x\n", u, v); if (unsigned v = _hb_arabic_pua_trad_map (u)) printf ("old %06x%04x\n", u, v); }
  for (unsigned u = 0; u < 0x110000; u++) if (joining_type (u) != JOINING_TYPE_X) printf ("join %x %u\n", u, joining_type (u));
  for (unsigned u = 0; u < 0x110000; u++) if (_hb_emoji_is_Extended_Pictographic (u)) printf ("picture %x 1\n", u);
  for (unsigned u = 0; u < 0x110000; u++) printf ("indic %x %u\n", u, hb_indic_get_categories (u));
  for (unsigned u = 0; u < 0x110000; u++) if (hb_use_get_category (u)) printf ("other %x %u\n", u, hb_use_get_category (u));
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


def machine(path):
    """The syllable grammar of a file for Ragel as a table: for each state the kind of syllable that may end in it or f, and for each
    category the next state."""
    text = re.sub(r'#.*', '', re.search(r'%%{\s*(?:#[^\n]*\n|\s)*export.*?}%%', open(path).read(), re.S).group(0)); kinds = re.findall(r'^\s+(\w+),', re.search(r'enum \w+_syllable_type_t {(.*?)}', open(path).read(), re.S).group(1), re.M)
    signs = {n: int(v) for n, v in re.findall(r'export\s+(\w+)\s*=\s*(\d+)', text)}; every = sorted(set(signs.values()))
    rules = dict(re.findall(r'(?<!export )\b(\w+)\s*=\s*([^;=>]+);', re.sub(r'export[^;]*;', '', text[:text.index('main :=')])))
    near, step = [], []  # the states reached for nothing, and those by a sign

    def state(): near.append(set()); step.append({}); return len(near) - 1

    def read(tokens):  # alternatives of sequences of repeated parts; gives the first and last state
        def one():
            t = tokens.pop(0)
            if t == '(': out = whole(); assert tokens.pop(0) == ')'
            elif t in rules: out = read(re.findall(r'\w+|[()|*+?.]', rules[t]))
            else:
                out = state(), state()
                for v in every if t == 'any' else [signs[t]]: step[out[0]].setdefault(v, set()).add(out[1])
            while tokens and tokens[0] in '*+?':
                how, a, b = tokens.pop(0), state(), state(); near[a].add(out[0]); near[out[1]].add(b)
                if how in '*?': near[a].add(b)
                if how in '*+': near[out[1]].add(out[0])
                out = a, b
            return out

        def row():
            a, b = one()
            while tokens and tokens[0] not in '|)':
                if tokens[0] == '.': tokens.pop(0)
                c, d = one(); near[b].add(c); b = d
            return a, b

        def whole():
            a, b = state(), state()
            while True:
                c, d = row(); near[a].add(c); near[d].add(b)
                if not tokens or tokens[0] != '|': return a, b
                tokens.pop(0)
        return whole()

    def spread(states):
        out, left = set(states), list(states)
        while left:
            for n in near[left.pop()]:
                if n not in out: out.add(n); left.append(n)
        return frozenset(out)

    ends, first = [], set()
    for rule, kind in re.findall(r'([^;{}]+?)\s*=>\s*{\s*found_syllable \((\w+)\)', re.sub(r'buffer->scratch_flags[^;]*;', '', text[text.index('main :=') + 10:])):
        rule = rule.replace('}', ' ').replace(';', ' ').strip().removeprefix('|*'); a, b = read(re.findall(r'\w+|[()|*+?.]', rule)); first.add(a); ends.append((b, kinds.index(kind)))
    sets, rows = [spread(first)], []
    while len(rows) < len(sets):
        now = sets[len(rows)]; done = next((k for b, k in ends if b in now), 15); row = f'{done:x}'
        for v in range(64):
            to = spread({n for q in now for n in step[q].get(v, ())})
            if to and to not in sets: sets.append(to)
            row += f'{sets.index(to) + 1:02x}' if to else '00'
        rows.append(row)
    assert len(sets) < 255; return rows


def vowels(path):
    """Two characters that look like one other vowel when written after each other, by script."""
    out, script, first, inner = [], '', [], False
    text = open(path).read(); folder = os.path.dirname(path)
    names = ''.join(open(os.path.join(folder, f)).read() for f in ('hb-common.h', 'hb-script-list.h') if os.path.exists(os.path.join(folder, f)))
    for t in re.finditer(r'case HB_SCRIPT_(\w+):|switch \(buffer->cur \((1?)\)|case (0x\w+)u:|matched = (0x\w+)u ==|if \((0x\w+)u == buffer->cur \(\)|(0x\w+)u == buffer->cur \(1\)|(break;)', text):
        a, which, sign, same, alone, other, over = t.groups()
        if a: script = ''.join(re.search(rf"HB_SCRIPT_{a}\s*=\s*HB_TAG\s*\(\s*'(.)'\s*,\s*'(.)'\s*,\s*'(.)'\s*,\s*'(.)'\s*\)", names).groups()); first = []; inner = False
        elif 'switch' in t.group(0): inner = bool(which)
        elif sign and not inner: first.append(int(sign, 16))
        elif sign: out += [(script, f, int(sign, 16)) for f in first]
        elif same: out += [(script, f, int(same, 16)) for f in first]
        elif alone: first = [int(alone, 16)]
        elif other and script == 'Taml': out += [(script, f, int(other, 16)) for f in first]
        elif over:
            if inner: inner = False if text[t.end():].lstrip().startswith('}') else inner
            else: first = []
    return sorted(set(out))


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
for name, key, about in ('SIMPLE_ARABIC', 'simple', 'Simplified'), ('OLD_ARABIC', 'old', 'Traditional'):
    const(name, f'Characters and where fonts of the kind {about} Arabic for Windows 3.1 have them.', [r[0] for r in more[key]], 10)
const('INDIC_RUNS', 'First and last character, what it does in a syllable of the scripts of India, Khmer and Myanmar, and where it stands.',
      [f'{a:06x}{b:06x}{v & 255:02x}{v >> 8:02x}' for a, b, v in numbers(more['indic'], int(more['indic'][-1][1]))], 16)
print(f'priv const INDIC_USUAL: u64 = {int(more["indic"][-1][1])}')
const('OTHER_RUNS', 'The same for the other scripts with syllables.', [f'{a:06x}{b:06x}{v:02x}' for a, b, v in numbers(more['other'], 0)], 14)
for name, file in ('INDIC_TABLE', 'indic'), ('KHMER_TABLE', 'khmer'), ('MYANMAR_TABLE', 'myanmar'), ('OTHER_TABLE', 'use'):
    const(name, 'How syllables are told apart: for each state the kind of syllable that may end there, f for none, and the next state for each of 64 kinds of letters, 0 for none and else one more than its place.',
          machine(os.path.join(sys.argv[2], f'hb-ot-shaper-{file}-machine.rl')), 129)
const('VOWEL_PAIRS', 'Scripts with two characters that get a circle between them, as together they look like another vowel.', [f'{s}{a:06x}{b:06x}' for s, a, b in vowels(os.path.join(sys.argv[2], 'hb-ot-shaper-vowel-constraints.cc'))], 16)
