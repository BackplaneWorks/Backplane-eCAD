// Gives SCH_IO_ALTIUM::LoadSchematicFile the properties that KiCad's project import sets.
// ALT_PRJ = the .PrjPcb; ALT_SCH = its schematics, separated by ':' (absent: the one file on the command line)
#include <dlfcn.h>
#include <link.h>
#include <sys/mman.h>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <map>
#include <string>
#include <vector>
struct U { std::string s; };
typedef std::map<std::string,U> P;
typedef void* (*F)(void*, const void*, void*, void*, const P*);
static F orig; static bool done;
static void* mine(void* self, const void* name, void* sch, void* app, const P* p){
    P* q=new P; if(p) *q=*p;
    (*q)["project_file"].s=getenv("ALT_PRJ");
    static char empty[256]; new(empty) std::wstring();
    if(const char* l=getenv("ALT_SCH")){ std::string s=l; int i=0; size_t k=0; while(k<=s.size()){ size_t e=s.find(':',k); if(e==s.npos)e=s.size(); (*q)["sch"+std::to_string(i++)].s=s.substr(k,e-k); k=e+1; } name=empty; }
    return orig(self,name,sch,app,q);
}
static int look(dl_phdr_info* i, size_t, void*){
    if(!strstr(i->dlpi_name,"_eeschema.kiface")) return 0;
    void* want=(void*)(i->dlpi_addr+strtoull(getenv("ALT_AT"),0,16)); int n=0;
    for(int k=0;k<i->dlpi_phnum;k++){ auto& h=i->dlpi_phdr[k]; if(h.p_type!=PT_LOAD||(h.p_flags&PF_X)||!(h.p_flags&PF_W)) continue;
        void** a=(void**)(i->dlpi_addr+h.p_vaddr); size_t c=h.p_memsz/8;
        for(size_t j=0;j<c;j++) if(a[j]==want){ orig=(F)want; void* pg=(void*)((size_t)&a[j]&~4095ul); mprotect(pg,8192,PROT_READ|PROT_WRITE); a[j]=(void*)mine; n++; } }
    fprintf(stderr,"shim: %d slots\n",n); done=true; return 1; }
extern "C" void* dlopen(const char* f,int m){ static auto r=(void*(*)(const char*,int))dlsym(RTLD_NEXT,"dlopen"); void* h=r(f,m); if(h&&!done&&getenv("ALT_PRJ")) dl_iterate_phdr(look,0); return h; }
