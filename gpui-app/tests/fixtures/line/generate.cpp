#include <cstdio>
#include <random>
#include <transline_calculations/microstrip.h>
#include <transline_calculations/stripline.h>
#include <transline_calculations/coupled_microstrip.h>
#include <transline_calculations/coupled_stripline.h>
using P=TRANSLINE_PARAMETERS; using O=SYNTHESIZE_OPTS; using S=TRANSLINE_STATUS;
static const double RHO=1.72e-8;
int main(int c,char**v){ if(c!=3) return 2; std::mt19937 r(atoi(v[2])); auto u=[&](double a,double b){return std::uniform_real_distribution<double>(a,b)(r);};
 for(int i=0;i<atoi(v[1]);i++){ int kind=i%4; bool pair=kind>1, in=kind&1;
  double er=u(2.1,10),above=u(0.05,1.6)*1e-3,below=u(0.05,1.6)*1e-3; if(i%8>=4&&in) below=above;
  double t=u(0.012,0.07)*1e-3,mh=(!in&&i%8<4)?u(0.005,0.05)*1e-3:0,me=mh>0?u(2.8,4.2):0,hz=std::pow(10,u(6,10.3));
  int want=(i/8)%(pair?3:2); if(!pair&&want==1) want=2; // 0 width 1 gap 2 delay
  double z=pair?u(70,130):u(35,90),w=want==0?0:u(0.08,0.6)*1e-3,s=!pair||want==1?0:u(0.08,0.5)*1e-3;
  TRANSLINE_CALCULATION_BASE*b; MICROSTRIP m; STRIPLINE st; COUPLED_MICROSTRIP cm; COUPLED_STRIPLINE cs;
  auto mask=[&](auto&q){ if(mh>0){q.SetParameter(P::SOLDERMASK_PRESENT,1);q.SetParameter(P::SOLDERMASK_THICKNESS,mh);q.SetParameter(P::SOLDERMASK_EPSILONR,me);q.SetParameter(P::SOLDERMASK_TAND,0.02);} };
  double H=above+t+below;
  if(kind==0){ b=&m; m.SetParameter(P::H,above); m.SetParameter(P::H_T,1e20); m.SetParameter(P::MUR,1); m.SetParameter(P::ROUGH,0); m.SetParameter(P::EPSILON_EFF,1); mask(m);}
  if(kind==1){ b=&st; st.SetParameter(P::STRIPLINE_A,above); st.SetParameter(P::H,H);}
  if(kind==2){ b=&cm; cm.SetParameter(P::H,above); cm.SetParameter(P::H_T,1e20); cm.SetParameter(P::ROUGH,0); mask(cm);}
  if(kind==3){ b=&cs; double A=above+0.5*t; cs.SetParameter(P::H,H); cs.SetParameter(P::STRIPLINE_A,COUPLED_STRIPLINE::IsCenteredOffset(A,H)?0:A);}
  b->SetParameter(P::EPSILONR,er); b->SetParameter(P::T,t); b->SetParameter(P::TAND,0.02); b->SetParameter(P::FREQUENCY,hz);
  b->SetParameter(P::SIGMA,1/RHO); b->SetParameter(P::MURC,1); b->SetParameter(P::PHYS_LEN,1); b->SetParameter(P::ANG_L,1); b->SetParameter(P::SKIN_DEPTH,1e-6);
  if(pair){ b->SetParameter(P::Z0_E,z/2);b->SetParameter(P::Z0_O,z/2);b->SetParameter(P::Z_DIFF,z);b->SetParameter(P::PHYS_S,s);} else b->SetParameter(P::Z0,z);
  b->SetParameter(P::PHYS_WIDTH,(!pair&&want==0)?0.001:w);
  bool ok=true; if(want==0) ok=b->Synthesize(pair?O::FIX_SPACING:O::DEFAULT); else if(want==1) ok=b->Synthesize(O::FIX_WIDTH); else b->Analyse();
  auto&R=want==2?b->GetAnalysisResults():b->GetSynthesisResults();
  double rw=R[P::PHYS_WIDTH].first, rs=pair?R[P::PHYS_S].first:0, rd=R[pair?P::UNIT_PROP_DELAY_ODD:P::UNIT_PROP_DELAY].first;
  bool good=R[P::PHYS_WIDTH].second==S::OK&&(!pair||R[P::PHYS_S].second==S::OK);
  printf("%d %.17g %.17g %.17g %.17g %.17g %.17g %.17g %d %.17g %.17g %.17g %d %.17g %.17g %.17g\n",kind,er,above,below,t,mh,me,hz,want,z,w,s,ok&&good,rw,rs,rd);
 }}
