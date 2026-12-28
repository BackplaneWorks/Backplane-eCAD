#!/usr/bin/env python3
"""`kicad-cli import` of KiCad's own boards, which makes a project: code, messages, files, settings and the board.

usage: own_project_import.py CLI [COUNT]    KICAD_CLI, KICAD_REF as in the other tests

All small demo and QA boards that keep design rules or net classes as before KiCad 6, and COUNT (60) others.
Ids are random and not compared, nor is the order of the board's lines. Exits 1 on any difference.
"""
import sys,os,re,json,subprocess,tempfile,shutil,random,collections
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
R=Path(os.environ.get('KICAD_REF') or Path(__file__).resolve().parents[2]/'.ref/Backplane_KiCad')
K=os.environ.get('KICAD_CLI') or os.path.expanduser('~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli'); C=os.path.abspath(sys.argv[1])
ID=re.compile(r'[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}')
bs=[p for d in('demos','qa/data') for p in sorted((R/d).rglob('*.kicad_pcb')) if p.stat().st_size<1500000]
old=[p for p in bs if re.search(r'\((net_class|trace_min|edge_clearance|user_\w+) ',p.read_text(errors='replace'))]
random.seed(4); bs=old+random.sample([b for b in bs if b not in old],int(sys.argv[2]) if len(sys.argv)>2 else 60); print(len(old),'with old settings')
T=Path(tempfile.mkdtemp())
def flat(v,p=''):
    if isinstance(v,dict):
        for k in v: yield from flat(v[k],p+'/'+k)
    elif isinstance(v,list) and any(isinstance(x,(dict,list)) for x in v):
        for i,x in enumerate(v): yield from flat(x,p+'/%d'%i)
    else: yield p,json.dumps(v)
def one(i):
    b=bs[i];res=[]
    for n,c in(('k',K),('o',C)):
        d=T/f'{i}{n}';d.mkdir();shutil.copy(b,d/'in.kicad_pcb')
        r=subprocess.run([c,'import','in.kicad_pcb','-o','out'],cwd=d,capture_output=True,text=True,timeout=100,env=dict(os.environ,BLOOD_KICAD_NO_BRIDGE='1'))
        cl=lambda s:re.sub(r'(?m)^\d\d:\d\d:\d\d( [AP]M)?: ','',s.replace(str(d),'DIR'))
        o={'code':r.returncode,'out':cl(r.stdout),'err':cl(r.stderr),'files':sorted(x.name for x in d.iterdir())}
        for f in('pro','prl'):
            q=d/('out.kicad_'+f)
            for k,v in(flat(json.loads(ID.sub('ID',q.read_text()))) if q.exists() else ()): o[f+k]=v
        q=d/'out.kicad_pcb'; o['pcb']=sorted(ID.sub('ID',q.read_text()).split('\n')) if q.exists() else None
        res.append(o)
    a,b2=res; return [(k,str(a.get(k))[:90],str(b2.get(k))[:90]) for k in sorted(set(a)|set(b2)) if a.get(k)!=b2.get(k)]
cnt=collections.Counter();ex={};same=0
with ThreadPoolExecutor(6) as p:
    for i,d in enumerate(p.map(one,range(len(bs)))):
        same+=not d
        for k,x,y in d: cnt[k]+=1; ex.setdefault(k,(bs[i].name,x,y))
print(same,'of',len(bs),'same');[print(n,k,*ex[k],sep=' | ') for k,n in cnt.most_common(45)]
shutil.rmtree(T)
sys.exit(same!=len(bs))
