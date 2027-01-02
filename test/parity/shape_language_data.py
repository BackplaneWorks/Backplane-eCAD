#!/usr/bin/env python3
"""Writes the languages that fonts can have letters of their own for, from HarfBuzz's table.

shape_language_data.py HARFBUZZ/src > pkg/kicad_plot/src/shape_language_data.blood
"""
import re, sys

text = open(sys.argv[1] + '/hb-ot-tag-table.hh', encoding='utf-8').read()
tag = lambda s: ''.join(re.findall(r"'(.)'", s)).replace(' ', '_')
plain, order = {}, []
for name in ('ot_languages2', 'ot_languages3'):
    body = re.search(name + r'\[\] = {(.*?)\n};', text, re.S).group(1)
    for row in re.findall(r'^\s+\{(HB_TAG\(.*?\)),\s*(HB_TAG\(.*?\)|HB_TAG_NONE)', body, re.M):
        key = tag(row[0]).strip('_')
        if key not in plain: plain[key] = ''; order.append(key)
        if 'NONE' not in row[1] and len(plain[key]) < 12: plain[key] += tag(row[1])
body = re.search(r'hb_ot_tags_from_complex_language \(.*?\n{(.*?)\n}', text, re.S).group(1)
rules, letter = [], ''
for m in re.finditer(r"case '(.)':|if \(((?:0 ==|lang_matches|subtag_matches).*?)\)\n\s+{(.*?)return true;", body, re.S):
    if m[1]: letter = m[1]; continue
    told = ''.join(tag(t) for t in re.findall(r'HB_TAG\([^)]*\)', m[3])); ask = m[2]
    parts = re.findall(r'"([^"]*)"', ask)
    if ask.startswith('0 == strcmp'): rules.append(f'={letter}{parts[0]}  {told}')
    elif ask.startswith('lang_matches'): rules.append(f'~{letter}{parts[0]}  {told}')
    elif ask.startswith('0 == strncmp'): rules.append(f'+{letter}{parts[0]} {parts[1]} {told}')
    else: rules.append(f'* {parts[0]} {told}')
assert len(rules) == body.count('return true;'), (len(rules), body.count('return true;'))


def lines(name, about, words, mark):
    out, row = [], ''
    for w in words:
        if len(row) + len(w) > 220: out.append(row); row = ''
        row += w + mark
    out.append(row)
    print(f'\n/// {about}\nconst {name}: [str; {len(out)}] = [')
    for r in out: print(f'    "{r}"')
    print(']')


print('/// The languages that fonts can have letters of their own for, from HarfBuzz 12.3.2 (Old MIT license). Written by test/parity/shape_language_data.py.')
print('namespace kicad_plot')
lines('LANGUAGES', 'Languages by their codes, each with the names fonts use for it, four letters each.', [f' {k}:{plain[k]}' for k in order], '')
lines('LANGUAGE_RULES', 'What is asked before that: `=` the whole name, `~` its beginning, `+` its beginning and a part, `*` a part; then the names.', rules, ';')
