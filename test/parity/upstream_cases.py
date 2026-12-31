#!/usr/bin/env python3
"""Small boards for the DRC and pour fixes KiCad made on the way to version 11, in up to three programs side by side.

usage: upstream_cases.py CLI [-v] [CASE...]    CASE is how a case's name starts; without one all run.
KICAD_CLI is the released KiCad (10.99.0-bp.17.4), KICAD11_CLI one of version 11; each is left out when it is not set.
Exits with 1 when a case differs from KiCad 11 that is not in `KNOWN`. Needs shapely."""
import collections,json,os,re,subprocess,sys,tempfile,uuid
from concurrent.futures import ThreadPoolExecutor
from shapely.geometry import Polygon
from shapely.ops import unary_union
OURS=os.path.abspath(sys.argv[1]); P=[(n,os.environ[e]) for n,e in(('174','KICAD_CLI'),('k11','KICAD11_CLI')) if os.environ.get(e)]+[('our',OURS)]
# Only how often one and the same finding is listed differs here, which KiCad 11 is still changing (315f40fafc8,
# a867f70a6b3): the first it lists once more, the second once less. We list both as often as 17.4 does.
KNOWN={'viavia','pads same spot'}
n=[0]
def U(): n[0]+=1; return '(uuid "%s")'%uuid.UUID(int=n[0]|0x4000<<64|0x8000<<48)
def board(items,layers='',setup=''): 
    return '(kicad_pcb (version 20250901) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (1 "F.Mask" user) (3 "B.Mask" user) (5 "F.SilkS" user) (7 "B.SilkS" user) (35 "F.Fab" user) (31 "F.CrtYd" user) (25 "Edge.Cuts" user) %s) (setup (pad_to_mask_clearance 0) %s) (net 0 "") (net 1 "A") (net 2 "B") (net 3 "GND")\n%s\n)'%(layers,setup,'\n'.join(items))
def edge(x0,y0,x1,y1): return '(gr_rect (start %g %g) (end %g %g) (stroke (width 0.05) (type solid)) (fill no) (layer "Edge.Cuts") %s)'%(x0,y0,x1,y1,U())
def seg(x0,y0,x1,y1,net,w=0.2,l='F.Cu'): return '(segment (start %g %g) (end %g %g) (width %g) (layer "%s") (net %d) %s)'%(x0,y0,x1,y1,w,l,net,U())
def zone(net,x0,y0,x1,y1,extra='',l='F.Cu'): return '(zone (net %d) (net_name "%s") (layer "%s") %s (hatch edge 0.5) (connect_pads (clearance 0.3)) (min_thickness 0.2) (fill yes (thermal_gap 0.3) (thermal_bridge_width 0.3)) %s (polygon (pts (xy %g %g) (xy %g %g) (xy %g %g) (xy %g %g))))'%(net,['','A','B','GND'][net],l,U(),extra,x0,y0,x1,y0,x1,y1,x0,y1)
F='(effects (font (size 1.5 1.5) (thickness 0.3)))'
def fp(ref,x,y,body,props=''): return '(footprint "l:x" (layer "F.Cu") %s (at %g %g) (property "Reference" "%s" (at 0 -8 0) (layer "F.Fab") %s %s) (property "Value" "v" (at 0 -9 0) (layer "F.Fab") %s %s) %s %s)'%(U(),x,y,ref,U(),F,U(),F,props,body)
def pad(num,x,y,net,sx=1,sy=1,shape='rect',extra='',kind='smd',layers='"F.Cu" "F.Mask"'): return '(pad "%s" %s %s (at %g %g) (size %g %g) (layers %s) %s (net %d "%s") %s)'%(num,kind,shape,x,y,sx,sy,layers,extra,net,['','A','B','GND'][net],U())
C={}
E40=lambda:edge(0,0,40,40)
C['field']=(board([E40(),zone(3,1,1,39,39),seg(3,3,9,3,3),fp('U1',20,20,pad('1',0,0,3),'(property "Net" "HELLO" (at 0 6 0) (layer "F.Cu") %s %s)'%(U(),F))]),'')
for r in (1,0.5,0.25):
  for c in ('top_left','top_left bottom_right'): 
    C['chamfer %g %s'%(r,c)]=(board([E40(),zone(3,1,1,39,39),seg(3,3,9,3,3),fp('U1',20,20,pad('1',0,0,1,4,4,'roundrect','(roundrect_rratio 0) (chamfer_ratio %g) (chamfer %s)'%(r,c)))]),'')
CR='(version 1)\n(rule c (constraint creepage (min 8mm)))'
el='(gr_ellipse (center 20 20) (major_radius 9) (minor_radius 0.6) (rotation_angle 90) (stroke (width 0.05) (type solid)) (fill no) (layer "Edge.Cuts") %s)'%U()
ea='(gr_ellipse_arc (center 20 20) (major_radius 9) (minor_radius 0.6) (rotation_angle 90) (start_angle 0) (end_angle 180) (stroke (width 0.05) (type solid)) (fill no) (layer "Edge.Cuts") %s)'%U()
for nm,e in(('none',''),('ellipse',el)): C['creep '+nm]=(board([E40(),e,seg(17,18,17,22,1),seg(23,18,23,22,2)]).replace('20250901','20261031'),CR)
for r in (1.5,2.5):
  C['creep short %g'%r]=(board([E40(),el.replace('radius 9','radius %g'%r),seg(17,18,17,22,1),seg(23,18,23,22,2)]).replace('20250901','20261031'),CR)
  C['creep sarc %g'%r]=(board([E40(),ea.replace('radius 9','radius %g'%r),'(gr_line (start 20 %g) (end 20 %g) (stroke (width 0.05) (type solid)) (layer "Edge.Cuts") %s)'%(20-r,20+r,U()),seg(17,18,17,22,1),seg(23,18,23,22,2)]).replace('20250901','20261031'),CR)
C['creep arc']=(board([E40(),'(arc (start 10 20) (mid 14 16) (end 18 20) (width 4) (layer "F.Cu") (net 1) %s)'%U(),seg(28,18,28,22,2)]),CR)
two=[E40(),seg(5,5,15,5,1),seg(5,5.5,15,5.5,2)]
for k,q in {'badfunc':"(condition \"A.nope('x')\") (constraint clearance (min 1mm))",'badargs':"(condition \"A.existsOnLayer()\") (constraint clearance (min 1mm))",'args2':"(condition \"A.existsOnLayer('F.Cu','x')\") (constraint clearance (min 1mm))",'noargs':"(condition \"A.isMicroVia('x')\") (constraint clearance (min 1mm))",'assertbad':"(constraint assertion \"A.nope('x')\")",'assertargs':"(constraint assertion \"A.existsOnLayer()\")",'badprop':"(condition \"A.Nope == 'x'\") (constraint clearance (min 1mm))",'assertprop':"(constraint assertion \"A.Nope == 'x'\")",'orbad':"(condition \"A.Type == 'Track' || A.nope('x')\") (constraint clearance (min 1mm))"}.items():
    C['expr '+k]=(board(two),'(version 1)\n(rule r %s)'%q)
for k,q in {'width':"(condition \"L == 'B.Cu'\") (constraint track_width (min 1mm))",'clearance':"(condition \"L == 'F.Cu' && A.Type == 'Track'\") (constraint clearance (min 1mm))",'ring':"(condition \"L == 'B.Cu'\") (constraint annular_width (min 3mm))",'not':"(condition \"L != 'F.Cu'\") (constraint track_width (min 1mm))",'part':"(condition \"A.Type == 'Footprint' && A.existsOnLayer('B.Cu')\") (constraint assertion \"A.Reference == 'x'\")"}.items():
    C['by layer '+k]=(board(two+[seg(5,10,15,10,1,0.2,'B.Cu'),fp('U1',20,20,pad('1',0,0,1,2,2,'circle','(drill 1)','thru_hole','"*.Cu"')),fp('U2',30,20,pad('1',0,0,2))]),'(version 1)\n(rule r %s)'%q)
C['starved']=(board([E40(),zone(3,1,1,39,20),seg(3,3,9,3,3),fp('U1',20,19.6,pad('1',0,0,3))]),'(version 1)\n(rule g (constraint thermal_relief_gap (min 0.4mm)) (severity warning))\n(rule s (constraint min_resolved_spokes 4))')
def t(x,y,l='F.SilkS',w=0.02,h=0.3,m=''): return '(gr_text "Ab" (at %g %g 0) (layer "%s") %s (effects (font (size %g %g) (thickness %g)) %s))'%(x,y,l,U(),h,h,w,m)
C['text']=(board([E40()]+[t(x,20,l,m=m) for x in(20,40,39,60) for l,m in(('F.SilkS',''),('F.SilkS','(justify mirror)'),('B.SilkS',''))]),'')
ln=lambda x0,x1,y:'(gr_line (start %g %g) (end %g %g) (stroke (width 0.2) (type solid)) (layer "F.SilkS") %s)'%(x0,y,x1,y,U())
C['silk']=(board([E40(),ln(20,60,10),ln(45,55,20),ln(20,60,30)]+[fp('U%d'%i,x,y,pad('1',0,0,1)) for i,(x,y) in enumerate(((25,10),(50,10),(50,20),(39.9,30),(41,30)))]),'')
C['creep arc2']=(board([E40(),'(arc (start 10 20) (mid 14 16) (end 18 20) (width 4) (layer "F.Cu") (net 1) %s)'%U(),seg(14,8,20,8,2)]),CR)
C['noNetZone']=(board([E40(),zone(0,1,1,39,39)]),'')
C['viavia']=(board([E40()]+['(via (at %g 20) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net %d) %s)'%(x,k,U()) for x,k in((20,1),(20.65,2))]),'')
C['pads same spot']=(board([E40(),fp('U1',20,20,pad('1',0,0,1,2,2,'circle','(drill 1)','thru_hole','"*.Cu" "*.Mask"')),fp('U2',20,20,pad('1',0,0,2,2,2,'circle','(drill 1)','thru_hole','"*.Cu" "*.Mask"'))]),'')
for y in (7,9,10): C['creep outer %d'%y]=(board([E40(),'(arc (start 10 20) (mid 14 16) (end 18 20) (width 4) (layer "F.Cu") (net 1) %s)'%U(),seg(14,y,20,y,2)]),CR)
FR='unconnected-(U1-Pad1)'
def freeb(items): return board(items).replace('(net 3 "GND")','(net 3 "GND") (net 4 "%s")'%FR).replace('(net 4 "")','(net 4 "%s")'%FR)
fpad=lambda:'(pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu" "F.Mask") (net 4 "%s") (pintype "free") %s)'%(FR,U())
C['free one net']=(freeb([E40(),fp('U1',20,20,fpad()),seg(15,20,20,20,1),seg(19,20.6,21,20.6,1)]),'')
C['free two nets']=(freeb([E40(),fp('U1',20,20,fpad()),seg(15,20,20,20,1),seg(20.2,20,25,20,2)]),'')
C['free two nets r']=(freeb([E40(),fp('U1',20,20,fpad()),seg(20.2,20,25,20,2),seg(15,20,20,20,1),seg(19,20.6,21,20.6,1)]),'')
anch=lambda:fp('J1',15,20,pad('1',0,0,1))+fp('J2',25,20,pad('1',0,0,2))
C['free held nets']=(freeb([E40(),anch(),fp('U1',20,20,fpad()),seg(15,20,20,20,1),seg(20.3,20,25,20,2)]),'')
C['free held nets r']=(freeb([E40(),anch(),fp('U1',20,20,fpad()),seg(20.3,20,25,20,2),seg(15,20,20,20,1)]),'')
C['zero track']=(board([E40(),seg(10,20,20,20,1),seg(15,20,15,20,2)]),'')
C['nested']=(board([E40(),zone(3,1,1,39,39,'(filled_polygon (layer "F.Cu") (pts (xy 1 1) (xy 39 1) (xy 39 39) (xy 1 39)))'),zone(1,10,10,20,20,'(filled_polygon (layer "F.Cu") (pts (xy 10 10) (xy 20 10) (xy 20 20) (xy 10 20)))')]),'','norefill')
C['off board shapes']=(board([E40(),'(gr_line (start 50 5) (end 60 5) (stroke (width 0.01) (type solid)) (layer "F.SilkS") %s)'%U(),'(gr_text_box "x" (start 50 10) (end 60 15) (layer "F.SilkS") %s (effects (font (size 0.3 0.3) (thickness 0.02))) (border yes) (stroke (width 0.01) (type solid)))'%U()]),'')
C['expr comma']=(board(two),"(version 1)\n(rule a (condition \"1mm, 2mm\") (constraint clearance (min 1mm)))")
C['spokes']=(board([E40(),zone(3,1,1,39,20),seg(3,3,9,3,3),fp('U1',20,19.6,pad('1',0,0,3))]),'')
# Rules for one layer hold on every layer that a via or a through pad has copper on (bb88e8f9327).
four=lambda items:board([E40()]+items).replace('(2 "B.Cu" signal)','(4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal)')
via=lambda x,y,more='',layers='"F.Cu" "B.Cu"',size=0.6,net=1:'(via %s (at %g %g) (size %g) (drill 0.3) (layers %s) %s (net %d) %s)'%(more.split('|')[0],x,y,size,layers,more.partition('|')[2],net,U())
hole=lambda ref,x,y,extra='',num='1',size=0.6,layers='"*.Cu" "*.Mask"':fp(ref,x,y,pad(num,0,0,1,size,size,'circle','(drill 0.3) '+extra,'thru_hole',layers))
drilled=[via(10,10),via(14,10,'blind|','"F.Cu" "In1.Cu"'),via(18,10,'|(remove_unused_layers yes) (keep_end_layers yes)'),via(22,10,'|(backdrill (size 0.5) (layers "B.Cu" "In2.Cu"))'),via(26,10,'|(padstack (mode front_inner_back) (layer "Inner" (size 0.5)) (layer "B.Cu" (size 0.8)))'),via(30,10,'buried|','"In1.Cu" "In2.Cu"'),via(34,10,'micro|','"In2.Cu" "B.Cu"'),hole('U1',10,20),hole('U2',14,20,'(remove_unused_layers yes) (keep_end_layers yes)'),
  fp('U3',20,20,pad('1',0,0,1,0.6,0.6,'circle','(drill 0.3)','thru_hole','"*.Cu" "*.Mask"')+pad('1',0.4,0,1,1,1)),seg(3,30,8,30,1),seg(3,32,8,32,1,l='B.Cu')]
for nm,lay in(('front','"F.Cu"'),('inner','inner'),('in2','"In2.Cu"'),('back','"B.Cu"'),('outer','outer')):
    for k,q in {'diameter':'via_diameter (min 0.7mm)','ring':'annular_width (min 0.2mm)','assert':"assertion \"A.Type == 'Text'\"",'most':'annular_width (max 0.1mm)'}.items():
        C['layer %s %s'%(k,nm)]=(four(drilled),'(version 1)\n(rule r (layer %s) (constraint %s))'%(lay,q))
for k,q in {'diameter':'via_diameter (min %gmm)','ring':'annular_width (min %gmm)'}.items():
    for nm,(p,r) in {'warn first':('(severity warning)',''),'warn last':('','(severity warning)'),'ignored first':('(severity ignore)',''),'warn both':('(severity warning)','(severity warning)')}.items():
        C['layer %s %s'%(k,nm)]=(four(drilled),'(version 1)\n(rule f (layer "F.Cu") (constraint %s) %s)\n(rule b (layer "B.Cu") (constraint %s) %s)'%(q%0.9,p,q%0.8,r))
# Teardrops on turned pads with round corners (682876468ce), and spokes measured to the pad itself (ee3e4456e74).
DROP='(teardrops (best_length_ratio 0.5) (max_length 1) (best_width_ratio 1) (max_width 2) (curved_edges %s) (filter_ratio 0.9) (enabled yes) (allow_two_segments yes) (prefer_zone_connections yes))'
SHAPES={'oval':(3,1.4,'oval',''),'roundrect':(3,1.6,'roundrect','(roundrect_rratio 0.35)'),'rect':(3,1.4,'rect',''),'circle':(1.6,1.6,'circle','')}
for deg in (0,30,45,90,200):
    for nm,(x,y,sh,more) in SHAPES.items():
        turned=lambda net,extra='':pad('1',0,0,net,x,y,sh,more+' '+extra).replace('(at 0 0)','(at 0 0 %g)'%deg,1)
        C['drop %s %g'%(nm,deg)]=(board([E40()]+[i for k,(cx,cy) in enumerate(((8,8),(20,8),(8,20),(20,20))) for i in (fp('U%d'%k,cx,cy,turned(1,DROP%('yes' if k%2 else 'no'))),seg(cx,cy,cx+(5,4,0,-5)[k],cy+(0,3,5,1)[k],1,0.3))]),'')
        C['spoke %s %g'%(nm,deg)]=(board([E40(),zone(3,1,1,39,39),seg(3,3,9,3,3)]+[i for k,(cx,cy) in enumerate(((10,10),(25,10),(10,25),(25,25))) for i in (fp('U%d'%k,cx,cy,turned(3)),seg(cx-4,cy+(1.6,1.8,2,2.4)[k],cx+4,cy+(1.6,1.8,2,2.4)[k],1,0.2))]),'')
# A track beside a pad with spokes at an angle to it, where the end of a spoke measured to the pad's box comes to lie in its clearance.
import math
for deg,to in ((0,0),(30,0),(0,45),(0,30),(20,60),(110,45)):
    for nm,(x,y,sh,more) in SHAPES.items():
        items=[E40(),zone(3,1,1,39,39),seg(3,3,9,3,3)]
        for k,(cx,cy) in enumerate(((10,10),(28,10),(10,28),(28,28))):
            w=math.radians(deg); u,v=(math.cos(w),-math.sin(w)),(math.sin(w),math.cos(w)); far=y/2+(0.75,0.9,1.05,1.3)[k]
            items+=[fp('U%d'%k,cx,cy,pad('1',0,0,3,x,y,sh,more+(' (thermal_bridge_angle %g)'%to if to else '')).replace('(at 0 0)','(at 0 0 %g)'%deg,1))]+[seg(*(round(q,4) for q in (cx+d*far*v[0]-3*u[0],cy+d*far*v[1]-3*u[1],cx+d*far*v[0]+3*u[0],cy+d*far*v[1]+3*u[1])),1,0.2) for d in (1,-1)]
        C['near spoke %s %g %g'%(nm,deg,to)]=(board(items),'')
# Copper between two clearances that is thinner than the zone allows is cut instead of joined (17e55920894). Between round and square pads,
# aligned and shifted, with a rule for the least width of copper or none, and in a large zone, which we fill in squares.
def pinched(shape,skew,many=0):
    items=[E40(),zone(3,1,1,39,39).replace('(min_thickness 0.2)','(min_thickness 0.25)'),seg(3,3,9,3,3)]
    for k,g in enumerate((0.1,0.2,0.235,0.237,0.238,0.239,0.245,0.3)):
        x,y=4+k*4.3,8
        for j in range(1+many): items+=[fp('U%d_%d_%d'%(k,j,i),x+i*skew,y+3.7*j+i*(1.6+g),pad('1',0,0,1,1,1,shape)) for i in (0,1)]
    return board(items)
for sh in ('circle','rect'):
    for skew in (0,0.4,0.9):
        for nm,ru in (('',''),(' wide','(version 1)\n(rule w (constraint connection_width (min 0.5mm)))')): C['pinch %s %g%s'%(sh,skew,nm)]=(pinched(sh,skew),ru)
    C['pinch %s many'%sh]=(pinched(sh,0.3,7),'')
# A footprint against its library's (e376f8b7109, b96d4a9e186, 66570d3ced6), and a symbol's settings against its footprint's (3391986e483).
line=lambda x0,y0,x1,y1,l='F.SilkS':'(fp_line (start %s %s) (end %s %s) (stroke (width 0.1) (type solid)) (layer "%s"))'%(x0,y0,x1,y1,l)
fourpts=lambda *q:'(fp_poly (pts %s) (stroke (width 0.1) (type solid)) (fill no) (layer "F.SilkS"))'%' '.join('(xy %s %s)'%z for z in q)
box='(fp_rect (start 0 0) (end 2 1) (stroke (width 0.1) (type solid)) (fill no) (layer "F.SilkS"))'
own='(pad "1" smd custom (at 0 0) (size 1 1) (layers "F.Cu") (options (clearance outline) (anchor rect)) (primitives (gr_rect (start -1 -1) (end 1 1) (width 0.1) (radius %s) (fill yes))))'
area=lambda x,layers='"F.Cu"',edge='edge',place='':'(zone (net 0) (net_name "") (layers %s) (hatch %s 0.5) (connect_pads (clearance 0)) (min_thickness 0.25) (keepout (tracks not_allowed) (vias allowed) (pads allowed) (copperpour allowed) (footprints allowed)) %s (fill (thermal_gap 0.5) (thermal_bridge_width 0.5)) (polygon (pts (xy %g 0) (xy %g 0) (xy %g 1))))'%(layers,edge,place,x,x+1,x+1)
put=lambda on,name:'(placement (enabled %s) (sheetname "%s"))'%(on,name)
three='"F.Cu" "In1.Cu" "In2.Cu"'
for nm,(here,lib) in {'same':(box,box),'order':(line(0,'0.000001',5,'0.000001')+line(0,3,5,3),line(0,0,5,0)+line('0.000001',3,5,3)),'ends':(line('-1.000001',-2,-1,-1),line(-1,-2,-1,-1)),
    'twice':(line(0,3,5,3)*2,line(0,0,5,0)+line(0,3,5,3)),'off':(line(0,0,5,'0.0001'),line(0,0,5,0)),'layer':(line(0,0,5,0,'F.Fab'),line(0,0,5,0)),
    'square':(fourpts((0,0),(2,'0.000005'),(2,1),(0,1)),box),'slant':(fourpts((0,0),(2,'0.02'),(2,1),(0,1)),box),'square both':(fourpts((0,0),(2,'0.000005'),(2,1),(0,1)),fourpts((0,0),(2,0),(2,1),(0,1))),
    'radius':(own%0.3,own%0.2),'radius same':(own%0.2,own%0.2),'areas':(area(0)+area(5,'"F.Cu"'),area(5,'"F.Cu"')+area(0)),'areas inner':(area(0)+area(5),area(5)+area(0,three)),'areas edge':(area(0,edge='full')+area(5),area(5)+area(0)),
    'areas twice':(area(0)+area(0),area(0)+area(5)),'placing':(area(0,place=put('yes','/a/')),area(0,place=put('yes','/a/'))),'placing name':(area(0,place=put('yes','/a/')),area(0,place=put('yes','/b/'))),'placing off':(area(0,place=put('no','/a/')),area(0,place=put('no','/b/'))),'placing on':(area(0,place=put('yes','/a/')),area(0,place=put('no','/a/')))}.items():
    # The areas of a placed footprint are written where they are on the board.
    placed=lambda t:re.sub(r'\(polygon.*?\)\)\)',lambda m:re.sub(r'xy (\S+) (\S+?)\)',lambda q:'xy %g %g)'%(float(q[1])+20,float(q[2])+20),m[0]),t)
    head=lambda q:'(property "Reference" "%s" (at 0 -8 0) (layer "F.Fab") %s) (property "Value" "v" (at 0 -9 0) (layer "F.Fab") %s)'%(q,F,F)
    C['lib '+nm]=(board([E40(),'(footprint "l:x" (layer "F.Cu") %s (at 20 20) %s (attr smd) %s)'%(U(),head('U1'),placed(here))]),'','lib',
        {'l.pretty/x.kicad_mod':'(footprint "x" (version 20250901) (generator "pcbnew") (layer "F.Cu") %s (attr smd) %s)'%(head('REF**'),lib),'fp-lib-table':'(fp_lib_table (version 7) (lib (name "l") (type "KiCad") (uri "${KIPRJMOD}/l.pretty") (options "") (descr "")))','b.kicad_pro':'{"meta":{"version":3}}'})
sym='(kicad_sch (version 20250610) (generator "eeschema") (uuid "11111111-0000-4000-8000-000000000001") (paper "A4") (lib_symbols (symbol "l:R" (exclude_from_sim no) (in_bom yes) (on_board yes) (property "Reference" "R" (at 0 0 0)) (property "Value" "v" (at 0 0 0)) (property "Footprint" "" (at 0 0 0)) (symbol "R_1_1" (pin passive line (at 0 0 0) (length 1) (name "" (effects (font (size 1 1)))) (number "1" (effects (font (size 1 1)))))))) (symbol (lib_id "l:R") (at 50 50 0) (unit 1) (exclude_from_sim no) (in_bom yes) (on_board yes) (in_pos_files %s) (dnp no) (uuid "11111111-0000-4000-8000-000000000002") (property "Reference" "R1" (at 50 48 0)) (property "Value" "v" (at 50 52 0)) (property "Footprint" "l:x" (at 50 50 0)) (instances (project "b" (path "/11111111-0000-4000-8000-000000000001" (reference "R1") (unit 1))))) (sheet_instances (path "/" (page "1"))))'
for a in ('yes','no'):
    for flag in ('','exclude_from_pos_files'):
        C['parity %s %s'%(a,flag or 'none')]=(board([E40(),'(footprint "l:x" (layer "F.Cu") %s (at 20 20) (property "Reference" "R1" (at 0 -8 0) (layer "F.Fab") %s) (property "Value" "v" (at 0 -9 0) (layer "F.Fab") %s) (path "/11111111-0000-4000-8000-000000000002") (attr smd %s) %s)'%(U(),F,F,flag,pad('1',0,0,0).replace('(net 0 "")',''))]),'','parity',{'b.kicad_sch':sym%a,'b.kicad_pro':'{"meta":{"version":3}}'})
def polys(f):
    out=[]
    for l,p in re.findall(r'\(filled_polygon\s+\(layer "([^"]+)"\)(.*?\)\s*\)\s*\))',open(f).read(),re.S):
        q=[(float(a),float(b)) for a,b in re.findall(r'\(xy (\S+) ([^\s)]+)\)',p)]
        if len(q)>2: out.append(Polygon(q).buffer(0))
    return unary_union(out) if out else Polygon()
def one(a):
    k,(n,x)=a
    with tempfile.TemporaryDirectory(dir=os.environ.get('BP_TMP')) as d:
        f=d+'/b.kicad_pcb'; open(f,'w').write(C[k][0]); 
        if C[k][1]: open(d+'/b.kicad_dru','w').write(C[k][1])
        kind=C[k][2] if len(C[k])>2 else ''
        for n_,t in (C[k][3] if len(C[k])>3 else {}).items(): os.makedirs(os.path.dirname(d+'/'+n_),exist_ok=True); open(d+'/'+n_,'w').write(t)
        q=subprocess.run([x,'pcb','drc','--severity-all','--all-track-errors',*(['--schematic-parity'] if kind=='parity' else []),*([] if len(C[k])>2 else ['--refill-zones','--save-board']),'--format','json','-o',d+'/j.json',f],capture_output=True,text=True,timeout=60)
        if not os.path.exists(d+'/j.json'): return k,n,('exit %d '%q.returncode+re.sub(r'/\S+/b\.','b.',(q.stderr or q.stdout)[-300:]).strip(),),None
        if kind in('lib','parity'):
            j=json.load(open(d+'/j.json')); return k,n,tuple(sorted(v['type']+' '+v['description'] for v in j['violations' if kind=='lib' else 'schematic_parity'] if kind=='parity' or v['type'].startswith('lib_'))),None
        return k,n,tuple(sorted(v['type']+' '+re.sub(r'.*?(\(.*\))?$',r'\1',v['description'])+' %s %s '%(v['severity'],v.get('layer',''))+str(sorted((i['pos']['x'],i['pos']['y']) for i in v['items'])) for v in json.load(open(d+'/j.json'))['violations'] if not v['type'].startswith(('lib_','track_dangl','via_dangl')))),polys(f)
want=[k for k in C if not [w for w in sys.argv[2:] if w!='-v'] or any(k.startswith(w) for w in sys.argv[2:])]
R={}
with ThreadPoolExecutor(5) as ex:
    for k,n_,v,p in ex.map(one,[(k,p) for k in want for p in P]): R[k,n_]=(v,p)
new=[]
for k in want:
    b=R[k,'our']; o=[]
    for m in [p[0] for p in P[:-1]]:
        a=R[k,m]; d=a[1].symmetric_difference(b[1]).area if a[1] is not None and b[1] is not None else -1
        o.append('%s %s pour %.4f'%(m,'same' if a[0]==b[0] else 'DIFF',d))
    print('%-34s'%k,'  |  '.join(o))
    for m in [p[0] for p in P[:-1]]:
        x,y=collections.Counter(R[k,m][0]),collections.Counter(b[0])
        if x!=y: print('     %s only'%m,[z[:150] for z in (x-y).elements()][:5],'  ours only',[z[:150] for z in (y-x).elements()][:5])
    if (k,'k11') in R and k not in KNOWN and (R[k,'k11'][0]!=b[0] or b[1] is not None and R[k,'k11'][1] is not None and R[k,'k11'][1].symmetric_difference(b[1]).area>1e-4): new.append(k)
    if '-v' in sys.argv: print('     ours',b[0][:6])
print(len(want),'cases;','differ from KiCad 11: '+', '.join(new) if new else 'no new difference')
sys.exit(bool(new))
