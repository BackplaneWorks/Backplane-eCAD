#!/usr/bin/env python3
"""Refill boards with two KiCads and ours, and compare every pour by shape.

usage: pour_versions.py KICAD_CLI OTHER_KICAD_CLI OURS BOARD.kicad_pcb...
Each program runs `pcb drc --refill-zones --save-board` on a copy of its own. For every pour that is not as in the first
KiCad: how many mm2 are in one of the two only, against the first KiCad, the other one, and between those two.
Zones without an ID in the file get a new one from each program and are listed as if they were not there.
"""
import os, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from shapely.geometry import Polygon
from shapely.ops import unary_union

SAME, NEAR = 1e-5, 1e-3  # mm2


def pours(file):
    out = {}
    for z in re.split(r'\n\t(?=\()', open(file, encoding='utf-8').read()):
        if not z.startswith('(zone'): continue
        outline = re.search(r'\(polygon\s+\(pts(.*?)\n\t\t\)', z, re.S); own = re.search(r'^\t\t\(uuid "([^"]+)', z, re.M)
        # Teardrops are made anew with new IDs, so they go by their outline.
        name = own[1] if own and '(teardrop' not in z else 'teardrop' + re.sub(r'\s+', ' ', outline[1] if outline else z[:300])[:90]
        for layer, points in re.findall(r'\(filled_polygon\s+\(layer "([^"]+)"\)(.*?\)\s*\)\s*\))', z, re.S):
            ring = [(float(x), float(y)) for x, y in re.findall(r'\(xy (\S+) ([^\s)]+)\)', points)]
            if len(ring) > 2: out.setdefault((name, layer), []).append(Polygon(ring).buffer(0))
    return {k: unary_union(v) for k, v in out.items()}


def one(board, programs):
    stem = board[:-len('.kicad_pcb')]; found = []
    with tempfile.TemporaryDirectory() as t:
        for i, exe in enumerate(programs):
            d = '%s/%d' % (t, i); os.mkdir(d)
            for end in ('.kicad_pcb', '.kicad_pro', '.kicad_dru'):
                if os.path.exists(stem + end): shutil.copy(stem + end, d + '/b' + end)
            r = subprocess.run([exe, 'pcb', 'drc', '--refill-zones', '--save-board', '-o', d + '/b.rpt', d + '/b.kicad_pcb'],
                               capture_output=True, text=True, timeout=900, env={**os.environ, 'BLOOD_KICAD_NO_BRIDGE': '1'})
            if r.returncode: return None, '%s ends with %d: %s' % (exe, r.returncode, (r.stderr or r.stdout)[-150:])
            found.append(pours(d + '/b.kicad_pcb'))
    first, other, ours = found; none = Polygon(); rows = []
    for k in sorted(set(first) | set(ours)):
        far = lambda a, b: a.get(k, none).symmetric_difference(b.get(k, none)).area
        rows.append((k, far(first, ours), far(other, ours), far(first, other)))
    return rows, ''


def main():
    programs, boards = sys.argv[1:4], sys.argv[4:]; total = same = big = as_other = bad = 0
    with ThreadPoolExecutor(6) as pool:
        for board, (rows, why) in zip(boards, pool.map(lambda b: one(b, programs), boards)):
            name = os.path.basename(board)
            if rows is None: bad += 1; print(name, 'not compared:', why, flush=True); continue
            for (zone, layer), a, b, c in rows:
                total += 1
                if a <= SAME: same += 1; continue
                big += a > NEAR; as_other += a > NEAR and b < min(2 * NEAR, a / 10)
                print('%s %s %s: %.6f from the first, %.6f from the other, %.6f between them' % (name, layer, zone[:36], a, b, c), flush=True)
    print('%d pours, %d as in the first KiCad; %d differ by over %g mm2, %d of these as in the other KiCad; %d boards not compared' % (total, same, big, NEAR, as_other, bad))
    return bad > 0


if __name__ == '__main__': sys.exit(main())
