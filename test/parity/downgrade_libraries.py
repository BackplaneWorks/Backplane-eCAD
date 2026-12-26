#!/usr/bin/env python3
"""`pcb downgrade` and `sch downgrade` with `--libraries` against KiCad: exit code, messages, report and every file.

usage: KICAD_QA=.../qa/data downgrade_libraries.py OURS KICAD [LIBRARIES-PER-KIND]

Folders with what KiCad does not copy, links, outputs that lead back into the library, a save that fails, hidden folders, taken and overlapping outputs, broken libraries. Ids
KiCad makes up are not compared, nor the order of the report's lines, which follows the file system in KiCad.
Given a relative path, KiCad's `sch downgrade` reads no symbols and reports no losses, so the paths here are absolute.
A broken library is left to KiCad and counts as such. Exits 1 on any other difference.
"""
import os,sys,re,shutil,subprocess,tempfile,glob
from pathlib import Path
from concurrent.futures import ThreadPoolExecutor
O,K=map(os.path.abspath,sys.argv[1:3]); Q=str(Path(os.environ['KICAD_QA']).resolve().parents[1])+'/'
T=Path(tempfile.mkdtemp(prefix='downlib-',dir=os.environ.get('BP_TMP')))
board=sorted(glob.glob(Q+'demos/**/pic_programmer.kicad_pcb',recursive=True))[0]; sch=board[:-3]+'sch'
fps=[f for f in sorted(glob.glob(Q+'qa/data/**/*.kicad_mod',recursive=True)) if os.path.getsize(f)<200000]
syms=[f for f in sorted(glob.glob(Q+'qa/data/**/*.kicad_sym',recursive=True)) if os.path.getsize(f)<300000]
def put(d,files):
    d.mkdir(parents=True)
    for i,f in enumerate(files): shutil.copy(f,d/(f'{i}_'+os.path.basename(f)))
def extras(d):
    (d/'readme.txt').write_text('hello'); (d/'empty').mkdir(); (d/'.hid').mkdir(); (d/'.hid/x.txt').write_text('x'); (d/'node_modules').mkdir(); (d/'a.lck').write_text('')
    (d/'cache').mkdir(); (d/'cache/CACHEDIR.TAG').write_text(''); (d/'x.kicad_prl').write_text('{}'); (d/'old-backups').mkdir(); (d/'old-backups/z').write_text('')
    (d/'_autosave-q.kicad_mod').write_text('junk'); (d/'.dotfile').write_text('y')
def scene(kind,name,files,tweak=None):
    s=T/'src'/kind/name; put(s/'lib'/'My.pretty',files); extras(s/'lib')
    if tweak: tweak(s)
    return s
cases=[]
def add(kind,s,opts,label): cases.append((kind,s,opts,label))
n=int(sys.argv[3]) if len(sys.argv)>3 else 6
for kind,files in (('pcb',fps),('sch',syms)):
    sel=[files[i*len(files)//n] for i in range(n)]
    for i,f in enumerate(sel):
        s=scene(kind,f's{i}',[f]); 
        for t in ('10.0','9.0'): add(kind,s,['--target',t,'--force'],os.path.basename(f)+' '+t)
    s=scene(kind,'all',sel)
    add(kind,s,['--target','9.0','--force'],'all'); add(kind,s,['--target','9.0','--dry-run'],'dry'); add(kind,s,['--target','9.0','--force','--drop-approximations'],'omit'); add(kind,s,['--target','9.0'],'no force')
    s=scene(kind,'link',sel[:1],lambda s:(s/'lib/l').symlink_to(s/'lib/empty')); add(kind,s,['--force'],'dirlink')
    s=scene(kind,'flink',sel[:1],lambda s:(s/'lib/l.txt').symlink_to(s/'lib/readme.txt')); add(kind,s,['--force'],'filelink')
    s=scene(kind,'bad',sel[:1],lambda s:(s/'lib/broken').symlink_to('nowhere')); add(kind,s,['--force'],'broken link')
    s=scene(kind,'hidden',sel[:1],lambda s:shutil.copy(sel[1],s/'lib/.hid')); add(kind,s,['--force','--target','9.0'],'library in hidden folder')
    s=scene(kind,'std',sel[:1]); add(kind,s,['--force','LIB=nolib'],'no folder'); add(kind,s,['--force','LIB=lib/'],'slash'); add(kind,s,['--force'],'relative'); add(kind,s,['--force','LIB=lib/readme.txt'],'a file'); add(kind,s,['--force','--variant','x'],'variant'); add(kind,s,['--force','LIB=.'],'dot'); add(kind,s,['--force','LIB=lib','OUT=lib/out'+('/b.kicad_pcb' if kind=='pcb' else '')],'out inside'); add(kind,s,['--force','LIB=lib','OUT=occ'+('/b.kicad_pcb' if kind=='pcb' else '')],'taken'); add(kind,s,['--force','LIB=lib','OUT=deep/er'+('/b.kicad_pcb' if kind=='pcb' else '')],'deep')
    s=scene(kind,'alias',sel[:1],lambda s:(s/'way').symlink_to('lib'))
    for to in ('way','way/nested','way/a/b'): add(kind,s,['--force','LIB=lib','OUT='+to+('/b.kicad_pcb' if kind=='pcb' else '')],'out inside by a link')
    add(kind,s,['--force','LIB=lib','OUT=new/er/'+('b'*250+'.kicad_pcb' if kind=='pcb' else 'b'*256)],'a name too long to save')
    s=scene(kind,'junk',sel[:1],lambda s:(s/('lib/j.kicad_mod' if kind=='pcb' else 'lib/j.kicad_sym')).write_text('(junk')); add(kind,s,['--force'],'junk library'); add(kind,s,['--dry-run'],'junk dry')
    s=scene(kind,'over',sel[:1],lambda s:(shutil.copytree(s/'lib',s/'pic_programmer.kicad_sch'))); add(kind,s,['--force','LIB=pic_programmer.kicad_sch'],'overlap')
def tree(d):
    out={}
    for r,ds,fs in os.walk(d):
        for x in ds: out[os.path.relpath(os.path.join(r,x),d)+'/']=''
        for x in fs:
            p=os.path.join(r,x); out[os.path.relpath(p,d)]=open(p,errors='replace').read() if os.path.exists(p) else 'broken'
    return out
U=re.compile(r'"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f-]{22}"'); LOG=re.compile(r'^\d\d:\d\d:\d\d(?: [AP]M)?: ',re.M)
def run(c,side):
    kind,s,opts,label=c; w=T/side/str(cases.index(c)); shutil.copytree(s,w/'p',symlinks=True); w=w/'p'
    src='in/pic_programmer.kicad_'+kind; (w/'occ/lib').mkdir(parents=True); shutil.copytree(os.path.dirname(board),w/'in')
    before=tree(w)
    lib,out='lib','out/b.kicad_pcb' if kind=='pcb' else 'out'; o=[]
    for x in opts:
        if x.startswith('LIB='): lib=x[4:]
        elif x.startswith('OUT='): out=x[4:]
        else: o.append(x)
    if kind=='sch' and label!='relative': lib=os.path.join(w,lib) if lib!='.' else lib
    r=subprocess.run([K if side=='k' else O,kind,'downgrade',*o,'--libraries',lib,'--report','rep.txt','-o',out,src],cwd=w,capture_output=True,text=True,timeout=100,env=dict(os.environ,BLOOD_KICAD_NO_BRIDGE='1'))
    fix=lambda t:U.sub('ID',LOG.sub('',t).replace(str(T/side),'T'))
    made={a:U.sub('ID',b) for a,b in tree(w).items() if before.get(a)!=b}
    if 'rep.txt' in made: made['rep.txt']='\n'.join(sorted(made['rep.txt'].split('\n')))
    return r.returncode,'\n'.join(sorted(fix(r.stdout).split('\n'))),fix(r.stderr),made
def one(c):
    k,o=run(c,'k'),run(c,'o'); bad=[]
    for nm,a,b in zip(('rc','out','err'),k,o):
        if a!=b: bad.append(f'{nm}: K {a!r:.300} | O {b!r:.300}')
    # KiCad puts what its system says about the name into words of its own. No file may be left behind.
    if 'too long' in c[3]: bad=[] if k[0] and o[0] else bad
    for f in sorted(set(k[3])|set(o[3])):
        a,b=k[3].get(f),o[3].get(f)
        if a!=b:
            if a is None or b is None: bad.append(f'only {"K" if b is None else "O"}: {f}')
            else:
                import difflib; d=[x for x in difflib.unified_diff(a.split('\n'),b.split('\n'),lineterm='',n=0) if x[0] in '+-' and x[:3] not in('+++','---')]; bad.append(f'{f}: {len(d)} lines {d[:4]}')
    return c,bad,o[2]
same=left=0
with ThreadPoolExecutor(6) as ex:
    for c,bad,err in ex.map(one,cases):
        if not bad: same+=1
        elif 'downgrade: unsupported' in err: left+=1
        else: print('DIFF',c[0],c[3],'\n   '+'\n   '.join(x[:700] for x in bad[:5]))
print(f'libraries: {same} of {len(cases)} the same, {left} left to KiCad'); shutil.rmtree(T)
sys.exit(same+left<len(cases))
