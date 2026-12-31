"""ps_diff.py OURS KICAD: compares two folders of PostScript plots by what each file draws.
Adjacent opaque polygons painted in the same solid ink may trade places.

Every painted thing is compared with the state that shows in it: colour, line width, dash and place. Closed solid fills can start at another corner and split straight edges at print precision. Numbers may
differ by one in the sixth digit. The header must be the same but for the date. KiCad picks colours again that are
already picked; that draws nothing and is not counted.
"""
from difflib import SequenceMatcher
import math
import os
import re
import sys

PAINT = {'stroke', 'poly0', 'poly1', 'poly2', 'rect0', 'rect1', 'rect2', 'cir0', 'cir1', 'cir2', 'arc0', 'arc1', 'arc2'}


def drawn(text):
    head, body = text.split('%%EndPageSetup\n', 1)
    head = re.sub(r'%%CreationDate:.*\n', '', head)
    width = head.strip().split('\n')[-1]
    color, dash, path, out = None, 'solidline', [], []
    lines = iter(body.split('\n'))
    for line in lines:
        op = line.rsplit(' ', 1)[-1]
        if op == 'setrgbcolor': color = line
        elif op == 'setlinewidth': width = line
        elif op in ('setdash', 'solidline'): dash = line
        elif op == 'newpath': path = []
        elif op in ('moveto', 'lineto'): path.append(line)
        elif op in PAINT:
            # A filled rectangle has no outline.
            state = (color,) if op in ('rect1', 'rect2') else (color, width, dash)
            # The prologue draws both kinds of filled shape alike.
            kind = op[:-1] + '1' if op.endswith('2') else op
            out.append((kind, line[:-len(op)].strip(), tuple(path), state))
            path = []
        elif line == '/origstate save def':
            data = [line]
            for line in lines:
                data.append(line)
                if line == 'origstate restore': break
            out.append(('image', '\n'.join(data), (), ()))
        elif line: out.append((line, '', (), ()))
    return head, out


def same_filled_path(a, b):
    """Check the same directed outline, including hole bridges, at PS precision."""
    if a[0] != 'poly1' or a[:2] != b[:2] or a[3] != b[3] or a[3][-1] != 'solidline':
        return False

    def vertices(lines):
        points = []
        for i, line in enumerate(lines):
            x, y, op = line.split()
            if op != ('lineto' if i else 'moveto'):
                return []
            point = float(x), float(y)
            if not points or points[-1] != point:
                points.append(point)
        if len(points) < 4 or points[0] != points[-1]:
            return []
        points.pop()
        start = min(range(len(points)), key=points.__getitem__)
        return points[start:] + points[:start + 1]

    x, y = vertices(a[2]), vertices(b[2])
    if not x or not y or x[0] != y[0]:
        return False
    if x == y:
        return True
    # Each unmatched run must follow the chord between its exact shared
    # endpoints, without doubling back. KiCad prints six significant figures.
    for op, l, r, u, v in SequenceMatcher(None, x, y, autojunk=False).get_opcodes():
        if op == 'equal':
            continue
        x0, y0 = x[l - 1]
        dx, dy = x[r][0] - x0, x[r][1] - y0
        length = math.hypot(dx, dy)
        if not length:
            return False
        for run in (x[l:r], y[u:v]):
            last = 0
            for px, py in run:
                along = (px - x0) * dx + (py - y0) * dy
                if not last <= along <= dx * dx + dy * dy:
                    return False
                last = along
                scale = max(abs(px), abs(py), 1)
                step = 10 ** (math.floor(math.log10(scale)) - 5)
                if abs((px - x0) * dy - (py - y0) * dx) > step * length:
                    return False
    return True


def near(a, b):
    if a == b: return True
    x, y = re.split(r'[ \n]', flat(a)), re.split(r'[ \n]', flat(b))
    if len(x) != len(y): return False
    for u, v in zip(x, y):
        if u == v: continue
        try: p, q = float(u), float(v)
        except ValueError: return False
        if abs(p - q) > 1.01e-5 * max(abs(p), abs(q)): return False
    return True


def flat(item):
    return ' '.join(str(p) if isinstance(p, str) else flat(p) for p in item if p is not None)


def first_difference(a, b):
    i = 0
    while i < min(len(a), len(b)):
        p, q = a[i], b[i]
        if near(p, q) or same_filled_path(p, q):
            i += 1
            continue
        # Windows KiCad can visit the two ends of a track in reverse order.
        # Require an exact transposition, including the entire paint state.
        if (p[0] == q[0] == 'poly1' and p[3] == q[3] and p[3][-1] == 'solidline'
                and i + 1 < min(len(a), len(b)) and a[i + 1] == q and b[i + 1] == p):
            i += 2
            continue
        return i
    return i if len(a) != len(b) else None


def compare(ours, kicad):
    """'' when both files draw the same, else what differs first."""
    a, b = (drawn(open(f, encoding='latin-1').read()) for f in (ours, kicad))
    if a[0] != b[0]:
        x, y = a[0].split('\n'), b[0].split('\n')
        return 'header: ' + next((f'{p!r} / {q!r}' for p, q in zip(x, y) if p != q), 'length')
    i = first_difference(a[1], b[1])
    if i is None:
        return ''
    if i == min(len(a[1]), len(b[1])):
        return f'{len(a[1])} items / {len(b[1])}'
    return f'item {i} of {len(a[1])}/{len(b[1])}: {str(a[1][i])[:170]} / {str(b[1][i])[:170]}'


if __name__ == '__main__':
    bad = 0
    names = sorted(set(os.listdir(sys.argv[1])) | set(os.listdir(sys.argv[2])))
    for n in names:
        pair = [os.path.join(d, n) for d in sys.argv[1:3]]
        why = compare(*pair) if all(map(os.path.exists, pair)) else 'only one has it'
        if why:
            bad += 1
            print(n, why)
    print(f'{len(names) - bad} of {len(names)} the same')
    sys.exit(bad != 0)
