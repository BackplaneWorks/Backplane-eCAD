"""Single tracks of StickHub drawn in KiCad's editor, each on its own board that lacks the track.

live_tracks.py KICAD DIR BOARDS PROJECT.kicad_pro JOBS.json MODE SCREEN I...

BOARDS has N_before.kicad_pcb from the app's test `what_shove_shows_can_be_laid` (KICAD_TEST_OUT), JOBS.json is the list of its
"job:" lines, [net, layer, start, cursor, N]. MODE is 1 to shove, 2 to walk around; I... count the jobs from 0. The grid starts
at the cursor's place, shift keeps it from snapping to copper, and a double click ends the track: Esc would take it back.
DIR/MODE_I has the pictures, the saved board t.kicad_pcb and, in out.json, the new tracks and vias. Zones are left out.
STEPS in the environment has the places of the mouse as parts of the way (".3 .7 1 1"), NUDGE the pixels it goes aside at the end (1). The view
is set up for the outline of StickHub."""
import sys,os,json,re,time
sys.path.insert(0,os.path.dirname(os.path.abspath(__file__))); import live_drag as L
L.KEYS.update(pgup=0xff55,pgdn=0xff56,end=0xff57)
kicad,d,src,pro,pj,mode,scr,*which=sys.argv[1:]; mode=int(mode); jobs=json.load(open(pj))
def go(i):
    net,layer,at,to,cor=jobs[i]; dd='%s/%d_%d'%(d,mode,i); os.makedirs(dd)
    s=open('%s/%d_before.kicad_pcb'%(src,i+1)).read(); s=re.sub(r'\n\t\(zone\b.*?\n\t\)','',s,flags=re.S)
    s=s.replace('\n\t(setup','\n\t(setup\n\t\t(grid_origin %.6f %.6f)'%tuple(to),1)
    f=dd+'/t.kicad_pcb'; open(f,'w').write(s); open(dd+'/t.kicad_pro','w').write(open(pro).read()); before=os.stat(f).st_mtime_ns
    L.config(dd,{'mode':mode},'0.5 mm'); c=dd+'/config/10.99/pcbnew.json'; j=json.load(open(c)); j['editing'].update(magnetic_pads=2,magnetic_tracks=2); json.dump(j,open(c,'w'))
    S=L.Screen(int(scr)); p=L.start(kicad,dd,f,S)
    try:
        for _ in range(200):
            time.sleep(0.25); w=[x for x in S.windows() if x[4]>600]
            if w: break
        time.sleep(1); L.settled(p,20); S.place(w[-1][0],0,0,L.W,L.H); S.focus(w[-1][0]); time.sleep(1); S.move(900,700); S.key('home',wait=1); L.settled(p)
        S.png(dd+'/home.png'); rows=S.grab()
        # The view is on the middle of the outline, (150,100); the plug end's edges at 143.9 and 156.1 give the scale.
        r=rows[870]; edge=lambda xs:[x for x in xs if min(r[4*x:4*x+3])>150]
        l,h=edge(range(835,856)),edge(range(1137,1158)); l,h=sum(l)/len(l),sum(h)/len(h); k=(h-l)/12.2; ox,oy=(l+h)/2+0.5,620.9
        q=lambda P:(ox+(P[0]-150)*k,oy+(P[1]-100)*k); print(i,net,layer,'px/mm %.3f middle %.1f'%(k,ox),flush=True)
        S.key('pgdn' if layer=='B.Cu' else 'pgup',wait=0.3)
        S.move(*q(at),wait=0.1); L.settled(p); S.key('x',wait=0.3); L.settled(p); S.png(dd+'/start.png')
        code=S.x.XKeysymToKeycode(S.d,L.C.c_ulong(L.KEYS['shift'])); hold=lambda on:(S.t.XTestFakeKeyEvent(S.d,code,on,L.C.c_ulong(0)),S.sync(.1)); hold(1)
        for t in [float(x) for x in os.environ.get('STEPS','.3 .7 1 1').split()]: S.move(*q((at[0]+(to[0]-at[0])*t,at[1]+(to[1]-at[1])*t)),wait=0.1); L.settled(p)
        n=int(os.environ.get('NUDGE','1'))
        if n: S.move(q(to)[0]+n,q(to)[1],wait=.1); L.settled(p); S.png(dd+'/nudged.png'); S.move(*q(to),wait=.1); L.settled(p)
        S.png(dd+'/lead.png')
        S.button(1); S.button(0); S.button(1); S.button(0); L.settled(p); hold(0); time.sleep(.3); S.png(dd+'/fixed.png'); S.key('esc'); S.key('esc'); L.settled(p); S.key('ctrl','s',wait=1)
        for _ in range(24):
            if os.stat(f).st_mtime_ns!=before: break
            time.sleep(.25)
        else: print(i,'not saved, nothing drawn'); S.png(dd+'/end.png'); return
        time.sleep(.5)
    finally: L.stop(p); S.close()
    t=open(f).read(); old=set(re.findall(r'\(uuid "([^"]+)"\)',s))
    json.dump({'job':jobs[i],'mode':mode,'tracks':{k:[v for v in l if v[4] not in old] for k,l in L.tracks(t,True).items() if any(v[4] not in old for v in l)},'vias':[v for v in L.vias(t) if v[3] not in old]},open(dd+'/out.json','w'))
for i in which:
    try: go(int(i))
    except Exception as e: print(i,'failed',repr(e))
