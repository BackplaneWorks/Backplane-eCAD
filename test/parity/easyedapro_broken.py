#!/usr/bin/env python3
"""`sch import` of EasyEDA Pro projects with a broken record, ours against KiCad's.

    easyedapro_broken.py path/to/kicad_cli

Of the projects in KiCad's tests one record is no JSON any more (N of them), or an entry of project.json is missing or
of the wrong kind (N / 2). SEED (1) and N (40) pick them, KEEP a folder to keep the files in: give those to
easyedapro_import.py to compare the boards. KiCad crashes on some entries of the wrong kind, where ours reads on.
"""
import importlib.util, json, os, random, sys, tempfile, zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("sch_easyedapro_cases", HERE / "sch_easyedapro_cases.py")
cases = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cases)
D = cases.QA
FS = sorted(D.glob("ProProject*.epro"))


def spoil(R,l):
    c=R.randrange(9); j=R.randrange(1,len(l)-1); q=[i for i,x in enumerate(l) if x=='"'] or [j]; d=[i for i,x in enumerate(l) if x.isdigit()] or [j]; p=[i for i,x in enumerate(l) if x in ",:"] or [j]
    if c==0: return l[:j]
    if c==1: k=R.choice(q); return l[:k]+l[k+1:]
    if c==2: k=R.choice(q); return l[:k+1]+R.choice(["\t","\x01","\\q","\\u12G4","\\ud800x","\x7f"])+l[k+1:]
    if c==3: k=R.choice(d); return l[:k]+R.choice(["-","01","1.","1e","1e999",".5","+1","1e+"])+l[k+1:]
    if c==4: k=R.choice(p); return l[:k]+R.choice([",,",";","","}","]","::"])+l[k+1:]
    if c==5: return l[:j]+R.choice("#{}[]nté\x00")+l[j:]
    if c==6: return l[:j]+l[j+1:]
    if c==7: k=R.choice(p); return l[:k+1]+R.choice(["nul","tru","NaN","fals3","'a'","//x"])+l[k+1:]
    return l[:len(l)-1] + R.choice(["","}","x"," ,"])


def walk(o,path=()):
    if isinstance(o,dict):
        for k,v in o.items(): yield (o,k); yield from walk(v)


def broken_records(out, seed, n):
    for i in range(n):
        R=random.Random(seed + i); v3=R.random()<.8
        src=next(D.glob("*LS2K*.epro2")) if v3 else R.choice(sorted(D.glob("ProProject*.epro"))); z=zipfile.ZipFile(src)
        with zipfile.ZipFile(out/f"{'v3' if v3 else 'v2'}_{seed + i}{src.suffix}","w") as w:
            for m in z.namelist():
                b=z.read(m)
                if m.endswith(".epru"):
                    ls=b.decode().split("\n"); k=R.choice([k for k,l in enumerate(ls) if len(l)>30]); ls[k]=spoil(R,ls[k]); b="\n".join(ls).encode()
                elif m=="project.json": b=spoil(R,b.decode()).encode()
                w.writestr(m,b)


def wrong_entries(out, seed, n):
    for i in range(n):
        R=random.Random(seed + i); src=R.choice(FS); z=zipfile.ZipFile(src); p=json.loads(z.read("project.json"))
        c=R.randrange(3)
        if c==0:
            t=[a for a,k in walk(p) if k=="3D Model Transform" and a[k]]; a=R.choice(t); v=a["3D Model Transform"].split(","); j=R.randrange(len(v)); v[j]=R.choice(["","x","1x","0;0"," 1","1e400","0x1p3","nan","1,"]); a["3D Model Transform"]=",".join(v)
        elif c==1:
            sec=R.choice(["footprints","devices"]); k=R.choice(sorted(p[sec])); e=p[sec][k]; w=R.choice(sorted(e)); 
            if R.random()<.5: del e[w]
            else: e[w]=R.choice([None,5,True,[1],{"a":1}])
        else:
            sec=R.choice(["footprints","devices","symbols"]); k=R.choice(sorted(p[sec])); del p[sec][k]
        with zipfile.ZipFile(out/f"entry_{seed + i}.epro","w") as w:
            for m in z.namelist(): w.writestr(m, json.dumps(p,ensure_ascii=False) if m=="project.json" else z.read(m))


def main():
    seed, n = int(os.environ.get("SEED", 1)), int(os.environ.get("N", 40))
    with tempfile.TemporaryDirectory() as folder:
        out = Path(os.environ.get("KEEP", folder))
        out.mkdir(parents=True, exist_ok=True)
        broken_records(out, seed, n)
        wrong_entries(out, seed, n // 2)
        sys.argv[2:] = [str(f) for f in sorted(out.iterdir()) if f.suffix in (".epro", ".epro2")] + ["--format", "auto"]
        return cases.diff.main()


if __name__ == "__main__":
    sys.exit(main())
