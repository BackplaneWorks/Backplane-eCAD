#!/usr/bin/env python3
"""old_sch_parity.py OURS KICAD SOURCE: `pcb drc --schematic-parity` of a board beside a schematic from before KiCad 6 (.sch). Each folder of KiCad's
demos and tests with such a schematic is copied, and every .sch in it gets an empty board, so that the report lists all its parts; also damaged ones."""
import json,os,shutil,subprocess,sys,tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
O,K,S=sys.argv[1:4]; top=Path(tempfile.mkdtemp(dir=os.environ.get("BP_TMP")))
EMPTY='(kicad_pcb (version 20240108) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user)) (setup) (net 0 ""))'
jobs=[]
for n,d in enumerate(sorted({p.parent for q in("demos","qa/data") for p in (Path(S)/q).rglob("*.sch")})):
    to=top/str(n); shutil.copytree(d,to,ignore=lambda _,names:[x for x in names if x.endswith((".step",".wrl",".kicad_pcb",".kicad_sch",".lck"))])
    for f in sorted(to.glob("*.sch")): jobs.append((f"{d.relative_to(S)}/{f.name}",f))
small=next(f for n,f in jobs if n.endswith("legacy_power4.sch")).read_text()
for n,t in {"nothing":"","words":"hello","first line":small.split("\n")[0],"half":small[:len(small)//2],"today":'(kicad_sch (version 20250114) (generator "eeschema") (uuid "99999999-2222-4333-8444-000000000000") (paper "A4") (lib_symbols))'}.items():
    d=top/n.replace(" ","_"); d.mkdir(); (d/"a.sch").write_text(t); jobs.append((n,d/"a.sch"))
def run(tool,f,who):
    b=f.with_suffix(".kicad_pcb"); b.write_text(EMPTY); out=f.with_suffix("."+who+".json")
    p=subprocess.run([tool,"pcb","drc","--schematic-parity","--severity-all","--format","json","-o",str(out),str(b)],capture_output=True,text=True,timeout=120,env=dict(os.environ,BLOOD_KICAD_NO_BRIDGE="1"))
    r=json.loads(out.read_text())["schematic_parity"] if out.exists() else None
    said=sorted(x for x in (p.stdout+p.stderr).replace(str(out),"OUT").split("\n") if x)
    return p.returncode,said,r and sorted((v["type"],v["severity"],v["description"],len(v["items"])) for v in r)
def one(j): return j[0],run(K,j[1],"k"),run(O,j[1],"o")
bad=rows=crashed=0
with ThreadPoolExecutor(int(os.environ.get("J","8"))) as p:
    for name,k,o in p.map(one,jobs):
        rows+=len(k[2] or [])
        if k==o: continue
        if k[0]==255 and any("Unhandled exception" in x for x in k[1]) and o[0]==0: crashed+=1; print(name,"KiCad crashes"); continue
        bad+=1
        for w,x,y in zip(("exit","words","rows"),o,k):
            if x!=y: print(name,w,([v for v in x if v not in y][:2],"|",[v for v in y if v not in x][:2],len(x),len(y)) if isinstance(x,list) and isinstance(y,list) else (x,"|",y)); break
print(f"{len(jobs)-bad-crashed} of {len(jobs)-crashed} the same, {rows} findings"); shutil.rmtree(top); sys.exit(bool(bad))
