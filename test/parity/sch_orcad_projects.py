#!/usr/bin/env python3
"""The project file that `import` makes of OrCAD Capture designs, ours against KiCad's: part variants, dashes and marks.

    sch_orcad_projects.py path/to/kicad_cli CLAYR6.DSN [KIND [FROM [N]]]

The designs are those of sch_orcad_designs.py. Every other one goes into a project that is there already.
"""
import sys,os,json,subprocess,tempfile,re,concurrent.futures as cf
from pathlib import Path
import sch_orcad_designs as D
from project_import_diff import norm_pro
K, O = D.KICAD, os.path.abspath(sys.argv[1])
data = Path(sys.argv[2]).read_bytes()
kind, first, n = (sys.argv[3:] + ['cis', '1', '30'][len(sys.argv) - 3:])[:3]
env=dict(os.environ,BLOOD_KICAD_NO_BRIDGE='1',KICAD_RUNTIME=str(Path(K).parent.parent))
def one(s):
    new,done=D.build(data,s,kind); r=[]
    with tempfile.TemporaryDirectory() as t:
        Path(t,'c.DSN').write_bytes(new)
        for i,c in enumerate((K,O)):
            d=Path(t,str(i)); d.mkdir()
            if s%2: (d/'p.kicad_pro').write_text(json.dumps({"schematic":{"drawing":{"dashed_lines_dash_length_ratio":7.0,"show_dnp_markers":True},"variants":[{"name":"Lite","description":"mine"},{"name":"Zed"}]},"text_variables":{"A":"b"}},indent=2))
            p=subprocess.run([c,'import','-o',str(d/'p.kicad_pro'),t+'/c.DSN'],capture_output=True,text=True,env=env)
            f=d/'p.kicad_pro'; r.append((p.returncode,norm_pro(json.loads(f.read_text())) if f.exists() else None))
    if s%2 and r[0][1] and r[1][1]:  # KiCad fills up a project that lacks settings; see only what the reader sets
        for i in 0,1: x=r[i][1]['schematic']; r[i]=(r[i][0],(x.get('variants'),{k:x['drawing'].get(k) for k in('dashed_lines_dash_length_ratio','dashed_lines_gap_length_ratio','show_dnp_markers')}))
    return s,r[0]==r[1],r
a, n, ok = int(first), int(n), 0
with cf.ThreadPoolExecutor(6) as ex:
    for s,same,r in ex.map(one,range(a,a+n)):
        ok+=same
        if not same: print(s,str(r)[:300] if s%2 else (r[0][0],r[1][0]))
print(ok,'same of',n)
sys.exit(ok != n)
