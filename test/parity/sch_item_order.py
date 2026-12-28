#!/usr/bin/env python3
"""The order of the items of a schematic page, against KiCad's.
sch_item_order.py OURS KICAD [ROUNDS] : random sheets of every mix of two and three kinds of item, each without a project, with one
that sets its own line width and default net class widths, and with one that has a class for some of the nets besides. A page passes when its DXF has the same entities in the same order."""
import collections,itertools,json,os,random,shutil,subprocess,sys,tempfile
from concurrent.futures import ThreadPoolExecutor
O,K=sys.argv[1:3]; N=int(sys.argv[3]) if len(sys.argv)>3 else 3
top=tempfile.mkdtemp(dir=os.environ.get("BP_TMP"))
def ents(p):
    L=open(p,errors="replace").read().split("\n"); L=[(a.strip(),b.strip()) for a,b in zip(L[::2],L[1::2])]; out=[]
    for a,b in L:
        if a=="0": out.append([b])
        elif out and a not in("5","330","360"): out[-1].append(a+"="+b)
    return [tuple(e) for e in out]
def u(r): return '(uuid "%08x-0000-4000-8000-%012x")'%(r.getrandbits(32),r.getrandbits(48))
def P(r): return round(r.randrange(8,200)*1.27,4),round(r.randrange(8,140)*1.27,4)
def size(r): return r.randint(2,30)*1.27,r.randint(2,12)*1.27
def pen(r): return r.choice(("0","0","0.3"))
def dot(r): x,y=P(r); return f"(junction (at {x} {y}) (diameter 0) (color 0 0 0 0) {u(r)})"
def cross(r): x,y=P(r); return f"(no_connect (at {x} {y}) {u(r)})"
def text(r): x,y=P(r); return f'(text "{"word "*r.randint(1,6)}" (exclude_from_sim no) (at {x} {y} {r.choice((0,90))}) (effects (font (size 1.27 1.27)) {r.choice(("","(justify left bottom)"))}) {u(r)})'
def box(r): x,y=P(r); a,b=size(r); return f'(text_box "t" (exclude_from_sim no) (at {x} {y} 0) (size {a:.4f} {b:.4f}) (margins 0.9525 0.9525 0.9525 0.9525) (stroke (width {pen(r)}) (type default)) (fill (type none)) (effects (font (size 1.27 1.27)) (justify left top)) {u(r)})'
def rect(r): x,y=P(r); a,b=size(r); return f"(rectangle (start {x} {y}) (end {x+a:.4f} {y+b:.4f}) (stroke (width {pen(r)}) (type default)) (fill (type none)) {u(r)})"
def line(kind):
    def f(r):
        x,y=P(r); a,b=size(r); a,b=r.choice(((a,0),(0,b),(a,b)) if kind=="polyline" else ((a,0),(0,b)))
        return f"({kind} (pts (xy {x} {y}) (xy {x+a:.4f} {y+b:.4f})) (stroke (width {pen(r)}) (type default)) {u(r)})"
    return f
def tip(r,n): return f'({n} {r.choice(("arrow","arrow_open","circle","square"))} (length {r.choice((0,2,5))}) (width {r.choice((0,3))}) (stroke (width {r.choice((0,0.4))}) (type default)))' if r.random()<.6 else ""
def arrow(r): x,y=P(r); a,b=size(r); a,b=r.choice(((a,0),(0,-b),(-a,b))); return f'(polyline (pts (xy {x} {y}) (xy {x+a:.4f} {y+b:.4f})) (stroke (width {pen(r)}) (type default)) {tip(r,"start_shape")} {tip(r,"end_shape")} {u(r)})'
def entry(r): x,y=P(r); return f"(bus_entry (at {x} {y}) (size 2.54 {r.choice(('','-'))}2.54) (stroke (width {pen(r)}) (type default)) {u(r)})"
def label(r): x,y=P(r); return f'(label "N{r.randint(1,99)}" (at {x} {y} {r.choice((0,90,180,270))}) (effects (font (size 1.27 1.27)) (justify left bottom)) {u(r)})'
def port(r): x,y=P(r); return f'(global_label "N{r.randint(1,99)}" (shape input) (at {x} {y} {r.choice((0,180))}) (effects (font (size 1.27 1.27)) (justify left)) {u(r)})'
F={"dot":dot,"cross":cross,"text":text,"box":box,"rect":rect,"wire":line("wire"),"bus":line("bus"),"polyline":line("polyline"),"arrow":arrow,"entry":entry,"label":label,"global":port}
own={"meta":{"version":3},"schematic":{"drawing":{"default_line_thickness":25.0}},"net_settings":{"meta":{"version":4},"classes":[{"name":"Default","wire_width":40,"bus_width":60,"line_style":0,"priority":2147483647}]}}
rich=json.loads(json.dumps(own)); rich["net_settings"]["classes"].append({"name":"Wide","wire_width":90,"bus_width":120,"line_style":0,"priority":0}); rich["net_settings"]["netclass_patterns"]=[{"netclass":"Wide","pattern":f"*N{k}*"} for k in range(1,6)]
mixes=[(a,) for a in F]+list(itertools.combinations(F,2)); three=list(itertools.combinations(F,3)); random.Random(1).shuffle(three); mixes+=three[:40]
def run(j):
    m,n,pro=j; name="-".join(m)+f"-{n}-{pro}"; r=random.Random(name); d=f"{top}/{name}"; os.mkdir(d)
    with open(d+"/a.kicad_sch","w") as f: f.write('(kicad_sch (version 20260306) (generator "eeschema") (uuid "99999999-2222-4333-8444-000000000000") (paper "A2") (lib_symbols) '+" ".join(F[r.choice(m)](r) for _ in range(r.randint(20,60)))+")")
    if pro: json.dump((own,rich)[pro-1],open(d+"/a.kicad_pro","w"))
    g=[]
    for w,x in(("k",K),("o",O)):
        p=subprocess.run([x,"sch","export","dxf","-o",f"{d}/{w}",d+"/a.kicad_sch"],env=dict(os.environ,BLOOD_KICAD_NO_BRIDGE="1"),capture_output=True,text=True)
        g.append(ents(f"{d}/{w}/a.dxf") if os.path.exists(f"{d}/{w}/a.dxf") else p.stderr[-200:])
    if g[0]==g[1] and isinstance(g[0],list): shutil.rmtree(d); return j,""
    if isinstance(g[0],str) or isinstance(g[1],str): return j,"no page"
    return j,"order" if collections.Counter(g[0])==collections.Counter(g[1]) else "contents"
bad=collections.Counter(); n=0
with ThreadPoolExecutor(int(os.environ.get("J","14"))) as p:
    for (m,_,pro),w in p.map(run,[(m,k,pro) for m in mixes for k in range(N) for pro in(0,1,2)]):
        n+=1
        if w: bad["+".join(m)+(("", " with project"," with classes")[pro]),w]+=1
for (m,w),k in bad.most_common(): print(m+":",w,k)
print(f"{n-sum(bad.values())} of {n} pages the same")
if bad: print("kept in",top)
else: shutil.rmtree(top)
sys.exit(bool(bad))
