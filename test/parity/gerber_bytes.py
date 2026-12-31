#!/usr/bin/env python3
"""Compares `pcb export gerbers` with KiCad's own, byte for byte.

    gerber_bytes.py CLI [BOARD...]
    gerber_bytes.py CLI --paired KICAD_SOURCE   # public demos and QA on every OS

Every file has to be there and be the same, but for creation timestamps.
Without boards it takes KiCad's demos and, where they are on this computer, FM1, QPP and FCC, and
then runs one board through the options. The collision fixture must reject ambiguous names
without writing anything and match KiCad for a selection with distinct filenames. Job files are compared by content,
including the generator and version.
"""
import concurrent.futures
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

KICAD = os.path.expanduser(os.environ.get(
    'KICAD_CLI', '~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli'))
DEMOS = os.path.join(os.path.dirname(os.path.dirname(KICAD)), 'share/kicad/demos')
STAMP = re.compile(rb'(?:(?<=TF\.CreationDate,)|(?<= date ))\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(?:[+-]\d\d:\d\d|Z)?')
MOST = 20_000_000
QA = ('embedded_table_rotated_legacy_v10', 'issue12831', 'issue22267', 'reverse_via', 'stonehenge',
      # For the job file: stackup sheets, own layer names, a footprint's outline, arcs by angle, press-fit pads, KiCad 9 masks.
      'ipc2581/dielectric-sublayer', 'odbpp/layer_name_collisions', 'ipc2581/edgecuts-circles-only', 'issue8909',
      'issue22826/issue22826', 'issue19325/issue19325', 'issue22751/issue22751',
      # Repeated points of a fill, barcodes, texts and tables on the board edge.
      'backplane_drc/gap0.5000-ring', 'issue24525/issue24525', '../downgrade/regressions/project_barcode/project_barcode',
      # Zones filled with lines.
      'stacked_pad_clearance/bb-ch340t', '../cli/artwork_generation_regressions/ZoneFill-4.0.7',
      # Copper that takes the net it touches, and track arcs without a bend.
      'plugins/allegro/boards/VCU118_REV2-0/8851_HW-U1-VCU118_REV2-0_071417',
      '../eeschema/spice_netlists/parallel_caps/parallel_caps',
      '../eeschema/netlists/legacy_power4/legacy_power4')
OPTIONS = [
    ['--no-x2'], ['--no-netlist'], ['--no-protel-ext'], ['--precision', '5'], ['--subtract-soldermask'],
    ['--use-drill-file-origin'], ['--board-plot-params'], ['--common-layers', 'Edge.Cuts,F.Fab'],
    ['--include-border-title'], ['--ibt', '--use-drill-file-origin', '-D', 'TITLE=Mine'],
    ['--disable-aperture-macros'], ['--erd', '--ev'], ['--sp', '--spn'],
    ['--hdnp'], ['--sdnp'], ['--cdnp'], ['--check-zones'],
]


def default_boards():
    out = []
    for folder, _, files in os.walk(DEMOS):
        for f in files:
            path = os.path.join(folder, f)
            if f.endswith('.kicad_pcb') and os.path.getsize(path) < MOST:
                out.append(path)
    mine = os.environ.get('KICAD_BOARDS') or os.path.expanduser('~/Documents/kicad-boards')
    for f in ('MVAVE_FM1/boards/fm1_main/fm1_main', 'usb-test-board/usb-test-board',
              'Quad_Power_Profiler/boards/quad_power_profiler/quad_power_profiler'):
        path = f'{mine}/{f}.kicad_pcb'
        if os.path.exists(path):
            out.append(path)
    # Boards of KiCad's own tests: a table, dashed lines, curves, text boxes, padstacks and a list of layers left out.
    top = subprocess.run(['git', '-C', os.path.dirname(os.path.abspath(__file__)), 'rev-parse', '--path-format=absolute',
                          '--git-common-dir'], capture_output=True, text=True).stdout.strip()
    for f in QA:
        path = f'{os.path.dirname(top)}/.ref/Backplane_KiCad/qa/data/pcbnew/{f}.kicad_pcb'
        if os.path.exists(path):
            out.append(path)
        else:
            print('MISSING', path)
    # Rigid-flex boards with their layers of material, bends and fabrication notes.
    for f in ('reinforced-flex', 'rigid-flex-bridge', 'two-bend-u-fold'):
        path = f'{os.path.dirname(top)}/.ref/Backplane_KiCad/demos/backplane-structure/{f}.kicad_pcb'
        if os.path.exists(path):
            out.append(path)
        else:
            print('MISSING', path)
    return sorted(out)


def lines(path):
    with open(path, 'rb') as f:
        return STAMP.sub(b'DATE', f.read()).split(b'\n')


def plots(folder):
    return {f for f in os.listdir(folder) if not f.endswith(('.gbrjob', '.json'))}


def flat(value, path=''):
    if isinstance(value, dict):
        return {k: v for name in value for k, v in flat(value[name], f'{path}.{name}').items()}
    if isinstance(value, list):
        return {k: v for i, one in enumerate(value) for k, v in flat(one, f'{path}[{i}]').items()}
    return {path: value}


def job(folder):
    """What the job file says, by path. The header names the program and the date."""
    said = {}
    for f in sorted(os.listdir(folder)):
        if f.endswith('.gbrjob'):
            with open(f'{folder}/{f}', encoding='utf-8', newline='') as g:
                read = json.load(g)
            read['Header'].pop('CreationDate', None)
            said.update(flat(read, f))
            with open(f'{folder}/{f}', encoding='utf-8', newline='') as g:
                said[f'{f} as text'] = [re.sub(r'("CreationDate":\s*)"[^"]*"', r'\1"DATE"', s) for s in g]
    return said


def compare(cli, board, options):
    env = {k: v for k, v in os.environ.items() if k != 'BLOOD_KICAD_BRIDGE'}
    env['BLOOD_KICAD_NO_BRIDGE'] = '1'
    with tempfile.TemporaryDirectory(dir=os.environ.get('BP_TMP')) as t:
        made = []
        rcs = []
        errs = []
        for name, program in (('kicad', KICAD), ('ours', cli)):
            made.append(f'{t}/{name}')
            r = subprocess.run([program, 'pcb', 'export', 'gerbers', *options, '-o', made[-1] + '/', board],
                               capture_output=True, env=env)
            rcs.append(r.returncode)
            errs.append(r.stderr.decode(errors='replace').strip().split('\n')[-1])
        if rcs[0]:
            if rcs[1] == rcs[0] and not (os.path.isdir(made[1]) and plots(made[1])):
                return 'REFUSED', f'both exit {rcs[0]}'
            return 'FAIL', f'kicad exit {rcs[0]} ({errs[0]}), ours exit {rcs[1]} ({errs[1]})'
        if rcs[1]:
            left = os.path.isdir(made[1]) and plots(made[1])
            declined = rcs[1] == 2 and not left
            return 'DECLINED' if declined else 'FAIL', f'ours: {errs[1]}'
        theirs, own = (plots(m) for m in made)
        wrong = [f'{f} only from {"KiCad" if f in theirs else "ours"}' for f in sorted(theirs ^ own)]
        for f in sorted(theirs & own):
            a, b = lines(f'{made[0]}/{f}'), lines(f'{made[1]}/{f}')
            if a != b:
                k = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
                pair = ' <> '.join(s[k].decode(errors='replace')[:60] if k < len(s) else 'end' for s in (a, b))
                wrong.append(f'{f} line {k}: {pair}')
        a, b = (job(m) for m in made)
        wrong += [f'{k}: {a.get(k)!r} <> {b.get(k)!r}' for k in [*a, *(k for k in b if k not in a)] if a.get(k) != b.get(k)]
        if wrong:
            return 'FAIL', '; '.join(wrong[:3])
        return 'PASS', f'{len(theirs)} files'


def all_ref_boards():
    top = subprocess.run(['git', '-C', os.path.dirname(os.path.abspath(__file__)), 'rev-parse', '--path-format=absolute',
                          '--git-common-dir'], capture_output=True, text=True).stdout.strip()
    ref = os.path.join(os.path.dirname(top), '.ref/Backplane_KiCad')
    out = []
    for sub in ('demos', 'qa/data'):
        base = os.path.join(ref, sub)
        for folder, _, files in os.walk(base):
            for f in sorted(files):
                if f.endswith('.kicad_pcb'):
                    out.append(os.path.join(folder, f))
    return sorted(out)


def main():
    cli = os.path.abspath(sys.argv[1])
    rest = sys.argv[2:]
    paired = len(rest) == 2 and rest[0] == '--paired'
    if paired:
        root = Path(rest[1]).resolve()
        ref = str(root)
        boards = sorted(p.as_posix() for p in (root / 'demos').rglob('*.kicad_pcb')
                        if p.stat().st_size < MOST)
        for name in QA:
            board = root / 'qa/data/pcbnew' / (name + '.kicad_pcb')
            if not board.is_file():
                raise FileNotFoundError(board)
            boards.append(board.as_posix())
        rest = []
    else:
        top = subprocess.run(['git', '-C', os.path.dirname(os.path.abspath(__file__)), 'rev-parse', '--path-format=absolute',
                              '--git-common-dir'], capture_output=True, text=True).stdout.strip()
        ref = os.path.join(os.path.dirname(top), '.ref/Backplane_KiCad')
    if rest == ['--options']:
        one = os.path.join(ref, 'demos/complex_hierarchy/complex_hierarchy.kicad_pcb')
        jobs = [(one, o) for o in OPTIONS]
        var_pcb = os.path.join(ref, 'qa/data/cli/variants/variants.kicad_pcb')
        if os.path.exists(var_pcb):
            jobs.append((var_pcb, ['--variant', 'v1']))
        vme = os.path.join(ref, 'demos/vme-wren/vme-wren.kicad_pcb')
        if os.path.exists(vme):
            jobs.append((vme, ['--board-plot-params']))
    elif rest == ['--all']:
        jobs = [(b, []) for b in all_ref_boards()]
    else:
        if not paired:
            boards = rest or default_boards()
        jobs = [(b, []) for b in boards]
        if not rest:
            one = next(b for b, _ in jobs if b.endswith('/complex_hierarchy.kicad_pcb'))
            jobs += [(one, o) for o in OPTIONS]
            # Its saved settings ask for a copper layer it does not have.
            jobs += [(b, ['--board-plot-params']) for b, _ in jobs if b.endswith('/video.kicad_pcb')]
    count = {}
    with concurrent.futures.ThreadPoolExecutor(int(os.environ.get('P', '3'))) as pool:
        for (board, options), (state, what) in zip(jobs, pool.map(lambda j: compare(cli, *j), jobs)):
            if state == 'DECLINED' and rest != ['--all'] and not rest:
                state = 'FAIL'
            count[state] = count.get(state, 0) + 1
            if rest != ['--all'] or state != 'PASS':
                print(state, os.path.basename(board), *options, what, flush=True)
    print(count)
    return 1 if count.get('FAIL') or count.get('DECLINED') else 0


if __name__ == '__main__':
    sys.exit(main())
