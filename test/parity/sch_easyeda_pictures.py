#!/usr/bin/env python3
"""`sch import` of EasyEDA schematics with bitmaps, ours against KiCad's.

    sch_easyeda_pictures.py path/to/kicad_cli

Makes files from the projects in KiCad's tests, with bitmaps on a sheet, turned and mirrored every way, and with bitmaps
inside symbols, in EasyEDA Standard and Pro v2 and v3: every kind of picture that KiCad reads, some cut off, and some in
a text that is not right. KEEP a folder to keep the files in.
"""
import base64, importlib.util, io, itertools, json, os, random, sys, tempfile, zipfile
from pathlib import Path

from PIL import Image

HERE = Path(__file__).resolve().parent
Q = Path(os.environ.get("KICAD_QA", Path(__file__).resolve().parents[2] / ".ref/Backplane_KiCad/qa/data"))
spec = importlib.util.spec_from_file_location("sch_easyedapro_cases", HERE / "sch_easyedapro_cases.py")
cases = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cases)


def more():
    """One small picture of each kind, from the pictures that are compared by themselves."""
    os.environ.setdefault("KICAD_CLI", "kicad-cli"); keep = sys.argv; sys.argv = [keep[0], keep[1]]
    sys.path.insert(0, str(HERE))
    import pictures_diff
    sys.argv = keep
    return pictures_diff.pictures()


MORE = more()
# Names in those pictures, and what wxWidgets calls the kind.
SEEN = [("gif", "gif"), ("gif-clear", "gif"), ("gif-laced", "gif"), ("tiff-tiff_lzw", "tiff"), ("tiff-see-1", "tiff"), ("pcx", "pcx"), ("ppm", "pnm"), ("tga-24", "tga"),
        ("xpm", "xpm"), ("ico", "x-ico"), ("cur", "x-cur"), ("ani", "x-ani"), ("iff", "x-iff"), ("bmp-24", "x-bmp")]


def find(o):
    if isinstance(o,dict):
        if isinstance(o.get("shape"),list): yield o
        for v in o.values(): yield from find(v)
    elif isinstance(o,list):
        for v in o: yield from find(v)


def on_sheets(out):
    def px(mode,w=7,h=4):
        im=Image.new("RGBA",(w,h))
        for y in range(h):
            for x in range(w): im.putpixel((x,y),((x*36)%256,(y*60)%256,(x*y*9)%256,255 if (x+y)%3 or mode!="RGBA" else 90))
        return im.convert(mode) if mode!="RGBA" else im
    def data(mode,kind="PNG",dpi=150,**k):
        b=io.BytesIO(); px(mode,**k).save(b,kind,**({"dpi":(dpi,dpi)} if dpi else {})); return base64.b64encode(b.getvalue()).decode()
    PICS={"rgb":("png",data("RGB")),"rgba":("png",data("RGBA")),"grey":("png",data("L")),"pal":("png",data("P")),"nodpi":("png",data("RGB",dpi=0)),"jpg":("jpeg",data("RGB","JPEG",w=24,h=16)),"bit":("png",data("1"))}
    pic=lambda n,k:(k,base64.b64encode(MORE[n]).decode())
    PICS.update({n:pic(n,k) for n,k in SEEN})
    PICS["jpg-cut"]=("jpeg",base64.b64encode(base64.b64decode(data("RGB","JPEG",w=24,h=16))[:-60]).decode()); PICS["png-cut"]=("png",base64.b64encode(base64.b64decode(data("RGB"))[:-40]).decode()); PICS["words"]=("png","aGVsbG8=")
    d=PICS["rgb"][1]; PICS["text-open"]=("png",d.rstrip("=")); PICS["text-lines"]=("png",d[:40]+"\n"+d[40:]); PICS["text-odd"]=("png",d[:41]+"!"+d[41:]); PICS["text-more"]=("png",data("RGBA")+"=")
    STEPS=["","rotate(90,400,300)","rotate(180,400,300)","rotate(270,400,300)"]
    FLIP=["","scale(-1,1)","scale(1,-1)","scale(-1,-1)"]
    easy=json.load(open(Q/"eeschema/io/easyeda/easy_sdr_coax_power_supply.json"))
    page=max(find(easy),key=lambda s:len(s["shape"]))
    keep=[s for s in page["shape"] if s.startswith("LIB")][:2]
    for (name,(kind,d)) in PICS.items():
        page["shape"]=list(keep)
        for i,(r,f,first) in enumerate(itertools.product(STEPS,FLIP,(0,1))):
            t=" ".join([r,f] if first else [f,r]).strip()
            page["shape"].append(f"I~{380+i*3}~{290+i*2}~70~40~0~data:image/{kind};base64,{d}~gge{i}~0~{t}~")
        json.dump(easy,open(out/f"std_{name}.json","w"))
    # Pro v2: one page of a test project with only the pictures added
    src=next(Q.glob("pcbnew/plugins/easyedapro/ProProject*.epro"))
    z=zipfile.ZipFile(src)
    for (name,(kind,d)) in PICS.items():
        with zipfile.ZipFile(out/f"v2_{name}.epro","w") as w:
            for m in z.namelist():
                b=z.read(m)
                if m.endswith("/1.esch"):
                    rows=[json.dumps(["OBJ",f"pic{i}","p.png",300+i*20,-300-i*10,70,40,t,f,f"data:image/{kind};base64,{d}",0]) for i,(t,f) in enumerate(itertools.product((0,90,180,270,45),(0,1)))]
                    b=b.rstrip(b"\r\n")+b"\r\n"+"\r\n".join(rows).encode()
                w.writestr(m,b)
    src=next(Q.glob("pcbnew/plugins/easyedapro/*LS2K*.epro2")); z=zipfile.ZipFile(src)
    for (name,(kind,d)) in PICS.items():
        with zipfile.ZipFile(out/f"v3_{name}.epro2","w") as w:
            for m in z.namelist():
                b=z.read(m)
                if m.endswith(".epru"):
                    ls=b.decode().split("\n"); at=next(i for i,l in enumerate(ls) if '"DOCHEAD"' in l and '"SCH_PAGE"' in l)
                    ls[at+1:at+1]=[json.dumps({"type":"OBJ","ticket":900000+i,"id":f"pic{i}"})+"||"+json.dumps({"startX":300+i*20,"startY":-300-i*10,"width":70,"height":40,"rotation":t,"isMirror":f,"content":f"data:image/{kind};base64,{d}"})+"|" for i,(t,f) in enumerate(itertools.product((0,90,180,270,45),(False,True)))]
                    b="\n".join(ls).encode()
                w.writestr(m,b)


def in_symbols(out):
    R=random.Random(5)
    def art(w,h,mode,kind="PNG",noise=False,dpi=150):
        im=Image.new("RGBA",(w,h))
        for y in range(h):
            for x in range(w):
                if noise: c=R.choice([(255,0,0,255),(0,0,0,255),(255,255,255,255),(0,0,255,120),(0,255,0,0)])
                else:
                    a=((x-w/2)**2/(w*w/5)+(y-h/2)**2/(h*h/5)); b=((x-w/2)**2/(w*w/30)+(y-h/3)**2/(h*h/30))
                    c=(200,30,30,255) if b<1 else (30,90,200,140) if a<1 else (x*255//w,y*255//h,60,255 if x>w//4 else 20)
                im.putpixel((x,y),c)
        b=io.BytesIO(); im.convert(mode).save(b,kind,dpi=(dpi,dpi)) if kind!="GIF" else im.convert("P").save(b,kind)
        return base64.b64encode(b.getvalue()).decode()
    P={}
    for m in ("RGB","RGBA","L","P","1"): P["s_"+m]=("image/png",art(9,6,m)); 
    P["noise"]=("image/png",art(24,18,"RGBA",noise=True)); P["noise3"]=("image/png",art(40,30,"RGB",noise=True))
    P["jpg"]=("image/jpeg",art(24,16,"RGB","JPEG")); P["jpgname"]=("image/jpg",art(24,16,"RGB","JPEG")); P["lie"]=("image/jpeg",art(9,6,"RGB")); P["lie2"]=("image/png",art(24,16,"RGB","JPEG"))
    P["bmp"]=("image/bmp",art(9,6,"RGB","BMP")); P["gif"]=("image/gif",art(9,6,"RGB","GIF")); P["xbmp"]=("image/x-bmp",art(9,6,"RGB","BMP"))
    P["mid"]=("image/png",art(150,120,"RGBA")); P["half"]=("image/png",art(400,300,"RGBA")); P["half3"]=("image/png",art(400,300,"RGB")); P["big"]=("image/png",art(350,250,"RGBA")); P["big3"]=("image/png",art(517,211,"RGB"))
    for n,k in SEEN: P["kind_"+n]=("image/"+k,base64.b64encode(MORE[n]).decode())
    P["jpgcut"]=("image/jpeg",art(24,16,"RGB","JPEG")[:-84]); P["unheard"]=("image/unheard",art(9,6,"RGB")); d=art(9,6,"RGB"); P["text_open"]=("image/png",d.rstrip("=")); P["text_odd"]=("image/png",d[:41]+"!"+d[41:]); P["text_space"]=("image/png",d[:40]+" "+d[40:])
    P["cut"]=("image/png",art(9,6,"RGB")[:60]); P["words"]=("image/png","aGVsbG8=")
    SIZE=[(70,40),(0.3,0.2),(-30,20)]
    easy=json.load(open(Q/"eeschema/io/easyeda/easy_sdr_coax_power_supply.json"))
    page=max(find(easy),key=lambda s:len(s["shape"])); libs=[s for s in page["shape"] if s.startswith("LIB")][:3]
    s2=next(Q.glob("pcbnew/plugins/easyedapro/ProProject*.epro")); s3=next(Q.glob("pcbnew/plugins/easyedapro/*LS2K*.epro2")); z2=zipfile.ZipFile(s2); z3=zipfile.ZipFile(s3)
    for name,(mime,d) in P.items():
        u=f"data:{mime};base64,{d}"
        large=len(d)>3000
        page["shape"]=[l+f"#@$Pimage~1~1~1~0~1~{300+i*7.3}~{200+i*3}~{SIZE[i][0]}~{SIZE[i][1]}~{u}~1~1" for i,l in enumerate(libs)]
        json.dump(easy,open(out/f"symbol_std_{name}.json","w"))
        with zipfile.ZipFile(out/f"symbol_v2_{name}.epro","w") as w:
            n=0
            for m in z2.namelist():
                b=z2.read(m)
                if m.endswith(".esym"):
                    if n<3 or not large:
                        sx,sy=SIZE[n%3]; b=b.rstrip(b"\r\n")+b"\r\n"+json.dumps(["OBJ","pic1","p.png",10.7+n,-13.4,sx,sy,90*(n%2),n%2,u,0]).encode()
                    n+=1
                w.writestr(m,b)
        with zipfile.ZipFile(out/f"symbol_v3_{name}.epro2","w") as w:
            for m in z3.namelist():
                b=z3.read(m)
                if m.endswith(".epru"):
                    o=[]; n=0
                    for l in b.decode().split("\n"):
                        o.append(l)
                        if '"DOCHEAD"' in l and '"SYMBOL"' in l:
                            if n<3 or not large:
                                sx,sy=SIZE[n%3]; o.append(json.dumps({"type":"OBJ","ticket":900000,"id":"pic1"})+"||"+json.dumps({"startX":10.7+n,"startY":-13.4,"width":sx,"height":sy,"rotation":90*(n%2),"isMirror":bool(n%2),"content":u})+"|")
                            n+=1
                    b="\n".join(o).encode()
                w.writestr(m,b)


def main():
    with tempfile.TemporaryDirectory() as folder:
        out = Path(os.environ.get("KEEP", folder))
        out.mkdir(parents=True, exist_ok=True)
        on_sheets(out)
        in_symbols(out)
        # A module of its own there: how a folder is compared is set in it.
        sys.argv[2:] = [str(f) for f in sorted(out.iterdir()) if f.suffix in (".json", ".epro", ".epro2")] + ["--format", "auto"]
        return cases.diff.main()


if __name__ == "__main__":
    sys.exit(main())
