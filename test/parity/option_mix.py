#!/usr/bin/env python3
"""Random mixes of options of the CLI exports and checks on KiCad's own designs, against kicad-cli: exit code, words, names of files, and what is in them. Of pdf, ps and 3D formats the contents are not compared: other scripts do.
What differs by nature is evened out: the program named in a file, dates, and libraries that a computer without KiCad does not find.

usage: option_mix.py OURS KICAD KICAD_SOURCE RUNS [SEED] [COMMAND]   KEEP=folder keeps the files that differ, SHOW=n tells n of each kind."""
import collections,difflib,hashlib,os,random,re,shutil,subprocess,sys,tempfile,zipfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
O,K=map(os.path.abspath,sys.argv[1:3]); R=Path(sys.argv[3]); N=int(sys.argv[4]); seed=int(sys.argv[5]) if len(sys.argv)>5 else 1; only=sys.argv[6] if len(sys.argv)>6 else ""
top=tempfile.mkdtemp(dir=os.environ["BP_TMP"],prefix="opt-"); KEEP=os.environ.get("KEEP")
B=sorted(f for d in("demos","qa/data") for f in (R/d).rglob("*.kicad_pcb") if f.stat().st_size<1_500_000)
S=sorted(f for d in("demos","qa/data") for f in (R/d).rglob("*.kicad_sch") if f.stat().st_size<1_500_000 and f.with_suffix(".kicad_pro").exists())
Y=sorted(f for d in("demos","qa/data") for f in (R/d).rglob("*.kicad_sym") if f.stat().st_size<400_000)
F=sorted(f for d in("demos","qa/data") for f in (R/d).rglob("*.pretty") if f.is_dir() and 0<len(list(f.glob("*.kicad_mod")))<60)
L=["F.Cu","B.Cu","In1.Cu","F.SilkS","B.SilkS","F.Mask","B.Mask","F.Paste","Edge.Cuts","F.Fab","B.Fab","F.CrtYd","Cmts.User","User.1"]
var=["-D X=1","-D REV=9","--variant A"]
fab=["--sp","--spn","--hdnp","--sdnp","--cdnp"]; bw=["-m","-n","--black-and-white","--subtract-soldermask","--check-zones"]+fab
sc=["--scale 2","--scale 0.5","--scale 0"]; ds=["--drill-shape-opt 0","--drill-shape-opt 1"]
sev=["--severity-all","--severity-error","--severity-warning","--severity-exclusions","--exit-code-violations","--format json","--units in","--units mils"]
bom=["--fields Reference,Value,QUANTITY","--fields *","--labels A,B,C","--group-by Value","--sort-field Value","--filter R*","--filter-scope all","--exclude-dnp","--field-delimiter ;","--ref-delimiter ;","--keep-tabs","--keep-line-breaks","--include-byte-order-mark","--variant A"]
P={"pcb export svg":(bw+sc+ds+["--page-size-mode 1","--page-size-mode 2","--fit-page-to-board","--exclude-drawing-sheet","--mode-single","--mode-multi","--cl Edge.Cuts"]+var,"o","L"),
"pcb export pdf":(bw+sc+ds+["--erd","--ev","--ibt","--mode-single","--mode-separate","--mode-multipage","--bg-color #102030","--no-property-popups","--cl Edge.Cuts"]+var,"o","L"),
"pcb export dxf":(["--erd","--ev","--ibt","--use-contours","--output-units mm","--output-units in","--use-drill-origin","--mode-single","--mode-multi","--drill-shape-opt 0","--cl Edge.Cuts","--sp","--cdnp"]+var,"o","L"),
"pcb export ps":(["--erd","--ev","--ibt","-m","-n","--black-and-white","--mode-single","--mode-multi","--drill-shape-opt 1","--scale 2","--track-width-correction 0.05","--force-a4"]+var,"o","L"),
"pcb export gerbers":(["--erd","--ev","--ibt","--no-x2","--no-netlist","--subtract-soldermask","--disable-aperture-macros","--use-drill-file-origin","--precision 5","--no-protel-ext","--check-zones","--board-plot-params","--cl Edge.Cuts"]+fab+var,"o/",""),
"pcb export drill":(["--format gerber","--drill-origin plot","--excellon-zeros-format suppressleading","--excellon-zeros-format suppresstrailing","--excellon-zeros-format keep","--excellon-oval-format route","-u in","--excellon-mirror-y","--excellon-min-header","--excellon-separate-th","--generate-map","--generate-report","--generate-tenting","--map-format svg","--map-format gerberx2","--map-format dxf","--map-format ps","--gerber-precision 5"],"o/",""),
"pcb export pos":(["--side front","--side back","--format csv","--format gerber","--units mm","--bottom-negate-x","--use-drill-file-origin","--smd-only","--exclude-fp-th","--exclude-dnp","--exclude-bom","--gerber-board-edge","--variant A"],"o",""),
"pcb export gencad":(["-f","--unique-pins","--unique-footprints","--use-drill-origin","--store-origin-coord"],"o",""),
"pcb export ipc2581":(["--precision 4","--units in","--mode bom","--mode stackup","--mode fabrication","--mode assembly","--mode test","--mode stencil","--sections BC","--net-names anonymous","--version B","--bom-rev 7","--bom-col-int-id Value","--bom-col-mfg-pn MPN","--ref-des omit","--check-zones"]+var,"o",""),
"pcb export odb":(["--precision 4","--units in","--data-set stackup","--data-set fabrication","--data-set assembly","--data-set test","--net-names anonymous","--origin drill","--product-name abc","--check-zones"]+var,"o.zip",""),
"pcb export vrml":(["-f","--no-unspecified","--no-dnp","--user-origin 25.4x25.4mm","--units mm","--units m","--units tenths"],"o.wrl",""),
"pcb export stats":(["--format json","--units in","--exclude-footprints-without-pads","--subtract-holes-from-board","--subtract-holes-from-copper"],"o",""),
"pcb drc":(sev+["--all-track-errors","--schematic-parity","--refill-zones","-D X=1"],"o",""),
**{f"pcb export {x}":(["--no-dnp","--no-unspecified","--drill-origin","--board-only","--subst-models"],"o."+x,"") for x in ("step","glb","stl","ply")},
"pcb export idf":(["--units mm","--units in","--origin center","--origin drill","--origin 0x0","--user-origin-x 10","--user-origin-y 5","--no-unspecified","--no-dnp","--explicit-height","--part-number-field MPN"],"o.emn",""),
"pcb export ipcd356":(["-o o"],"o",""),
"pcb export specctra":(["-D X=1"],"o.dsn",""),
"pcb export stackup":(["--format json","--units in","--exclude-color","--exclude-material","--exclude-thickness","--exclude-epsilon-r","--exclude-loss-tangent","--exclude-finish","--exclude-board-options"],"o",""),
"pcb export bom":(bom,"o",""),
"sch export dxf":(["-b","-e","--draw-hop-over","--pages 1","--pages 2,3","--default-font Ubuntu"]+var,"o",""),
"sch export png":(["-b","-e","-n","--draw-hop-over","--pages 1","--dpi 72","--no-antialias"]+var,"o",""),
"sch export python-bom":(["-o o"],"o",""),
"sym export svg":(["--black-and-white","--include-hidden-pins","--include-hidden-fields"],"o",""),
"fp export svg":(["--sp","--spn","--hdnp","--sdnp","--cdnp","--black-and-white","-D X=1","-l F.Cu,F.SilkS","-l F.Fab,B.Cu"],"o",""),
"pcb export hyperlynx":(["-D X=1"],"o.hyp",""),
"sch erc":(sev+["-D X=1"],"o",""),
"sch export svg":(["-b","-e","--draw-hop-over","-n","--pages 1","--pages 2,3","--default-font Ubuntu"]+var,"o",""),
"sch export pdf":(["-b","-e","--draw-hop-over","-n","--pages 1","--exclude-pdf-property-popups","--exclude-pdf-hierarchical-links","--exclude-pdf-metadata"]+var,"o",""),
"sch export ps":(["-b","-e","--draw-hop-over","--pages 1"]+var,"o",""),
"sch export netlist":(["--format "+x for x in("kicadxml","cadstar","orcadpcb2","spice","spicemodel","pads","allegro")]+["--variant A"],"o",""),
"sch export bom":(bom+["--keep-tabs"],"o","")}
def read(p,d):
    if p.suffix==".zip":
        try: z=zipfile.ZipFile(p); return {n:z.read(n) for n in z.namelist() if not n.endswith("/")}
        except Exception: pass
    return {"":p.read_bytes()}
def parts(t):
    """KiCad describes a GenCAD device by the footprint of that shape with the lowest address: any that has the shape will do."""
    own={}
    for m in re.finditer(r'(?ms)^COMPONENT .*?^DEVICE ("[^\n]*)\n(.*?)(?=^COMPONENT |^\$)',t):
        v=re.search(r'(?m)^SHEET ("[^\n]*)',m[2]); own.setdefault(m[1],[]).append(re.sub(r'^"RefDes: .*?, Value: ','"',v[1]) if v else "")
    def one(m):
        have=own.get(m[1],[])
        if len(have)<2 or m[2] not in have: return m[0]
        return f"DEVICE {m[1]}\nPART one of {sorted(set(have))}\nPACKAGE of that"
    return re.sub(r'(?m)^DEVICE ("[^\n]*)\nPART ("[^\n]*)\nPACKAGE [^\n]*',one,t)
def clean(b,d):
    t=b.decode("latin1").replace(d,"DIR")
    if t.startswith("$HEADER\nGENCAD"): t=parts(t)
    t=re.sub(r"\d{4}/\d\d/\d\d\.\d+:\d\d?:\d\d?","WHEN",t)
    t=re.sub(r"\d{4}[-/.]\d\d[-/.]\d\d(?:[T, ]+\d\d[:.]\d\d(?:[:.]\d\d)?)?(?:[+-]\d\d:?\d\d|Z)?","WHEN",t); t=re.sub(r"(?<![.\d])20\d\d[01]\d[0-3]\d[ .T]?[0-2]\d[0-5]\d[0-5]\d\b|D:\d{14}","WHEN",t)
    t=re.sub(r"\b\d\d?:\d\d?:\d\d?\b(?: [AP]M)?","CLOCK",t); t=re.sub(r"GenerationSoftware,[^*]*|G04 Created by [^\n]*|Export time [^\n]*|.Vendor.: .[^\n]*|.Application.: .[^\n]*|.Version.: .(?:0\.1|10\.99)[^\n]*|<SoftwarePackage name=[^>]*>|; DRILL file [^\n]*|KiCad 10\.99[^\n\"]*|kicad-blood [^\n\"]*|Backplane[^\n\"]*kicad-blood[^\n\"]*","SOFT",t)
    t=re.sub(r"The current configuration does not include the (symbol|footprint) library '([^']*)'|The (symbol|footprint) library '([^']*)' (?:was not found at '[^']*'|is not enabled in the current configuration)",lambda m:"NOLIB "+(m[2] or m[4]),t)
    t=re.sub(r"\n?warning: (?:KiCad's 3D model folder was not|the 3D model of )[^\n]*","",t); t=re.sub(r"\n([\t ]*)(?:\(libraries\)|<libraries/>|\(libraries\n.*?\n\1\)|<libraries>.*?\n\1</libraries>)","\nLIBS",t,flags=re.S)
    return re.sub(r"(Mon|Tue|Wed|Thu|Fri|Sat|Sun)\w* .*\d{4}","DAY",t)
def run(tool,cmd,opts,out,f,d):
    os.makedirs(d+"/o" if cmd[:3]=="fp " else d) # KiCad does not make the folder of footprints.
    try: p=subprocess.run([tool,*cmd.split(),*opts,"-o",d+"/"+out,str(f)],capture_output=True,text=True,errors="replace",timeout=30,cwd=d,env=dict(os.environ,BLOOD_KICAD_NO_BRIDGE="1",LC_ALL="C.UTF-8"))
    except subprocess.TimeoutExpired: shutil.rmtree(d); return None
    fs={str(q.relative_to(d))+(":"+n if n else ""):clean(b,d) for q in sorted(Path(d).rglob("*")) if q.is_file() for n,b in read(q,d).items()}
    shutil.rmtree(d); return p.returncode,sorted(clean((p.stdout+"\n"+p.stderr).encode(),d).split("\n")),fs
def one(i):
    r=random.Random(f"{seed}-{i}"); cmd=r.choice([c for c in P if only in c]); pool,out,l=P[cmd]
    f=r.choice({"p":B,"sc":S,"sy":Y,"fp":F}["p" if cmd[0]=="p" else cmd[:2]]); opts=[]; used=set()
    for x in r.sample(pool,min(len(pool),r.choice([1,1,2,3,4]))):
        h=x.split()[0]
        if h in used: continue
        used.add(h); opts+=x.split(" ",1)
    if l: opts+=["-l",",".join(r.sample(L,r.randint(1,4)))]
    a=run(O,cmd,opts,out,f,f"{top}/{i}-a"); b=run(K,cmd,opts,out,f,f"{top}/{i}-b")
    if a is None or b is None: return cmd,opts,f,"slow",f"ours {a is None} kicad {b is None}"
    if a[0]!=b[0]: return cmd,opts,f,"exit",f"{a[0]} {b[0]} {[x for x in a[1] if x][:2]} | {[x for x in b[1] if x][:2]}"[:400]
    # KiCad draws ids at random for things that have none; ours are made from the file. One of ours stands for one of KiCad's.
    to,back,kept,made={},{},set(),False
    if "json" in opts and cmd in("sch erc","pcb drc"):
        made=True
        for q in Path(f).parent.rglob("*.kicad_*"):
            if q.suffix!=".lck" and q.is_file(): kept|=set(re.findall(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}",q.read_text(errors="replace").lower()))
    def same(p,q):
        m,n=(re.fullmatch(r'(\s*"uuid(?:_path)?": ")([^"]*)(",?)',v) for v in(p,q))
        if not m or not n or m[1]!=n[1] or m[3]!=n[3]: return p
        g,h=m[2].split("/"),n[2].split("/")
        if len(g)!=len(h): return p
        for v,w in zip(g,h):
            if v!=w and not (made and v not in kept and w not in kept and all(re.fullmatch(r"[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}",u) for u in(v,w)) and to.setdefault(v,w)==w and back.setdefault(w,v)==v): return p
        return q
    for n in a[2]:
        x,y=a[2][n].split("\n"),b[2].get(n,"").split("\n")
        if len(x)==len(y): a[2][n]="\n".join(map(same,x,y))
    if a[1]!=b[1]: return cmd,opts,f,"words",f"{[x for x in a[1] if x not in b[1]][:2]} | {[x for x in b[1] if x not in a[1]][:2]}"[:400]
    if set(a[2])!=set(b[2]): return cmd,opts,f,"files",f"{sorted(set(a[2])-set(b[2]))[:4]} | {sorted(set(b[2])-set(a[2]))[:4]}"
    if cmd.split()[-1] in ("pdf","ps","vrml","step","glb","stl","ply","png"): return
    for n in a[2]:
        if n.endswith((".pdf",".ps")): continue
        if a[2][n]!=b[2][n]:
            x,y=a[2][n].split("\n"),b[2][n].split("\n")
            if KEEP: Path(KEEP,f"{i}-a").write_text(a[2][n]); Path(KEEP,f"{i}-b").write_text(b[2][n])
            k=next((q for q in range(min(len(x),len(y))) if x[q]!=y[q]),min(len(x),len(y)))
            return cmd,opts,f,"order" if sorted(x)==sorted(y) else "contents",f"#{i} {n} line {k+1}: {x[k:k+1]} | {y[k:k+1]}"[:330]
with ThreadPoolExecutor(int(os.environ.get("J","10"))) as p: got=[x for x in p.map(one,range(N)) if x]
C=collections.Counter((g[0],g[3]) for g in got); print(N,"runs",len(got),"differ"); 
for k,v in C.most_common(): print(v,*k)
seen=collections.Counter()
for g in sorted(got,key=lambda g:(g[3]!="exit",g[0],g[3])):
    seen[g[0],g[3]]+=1
    if seen[g[0],g[3]]<=int(os.environ.get("SHOW","4")): print("--",g[3],g[0],*g[1],g[2].name,"::",g[4])
shutil.rmtree(top)
