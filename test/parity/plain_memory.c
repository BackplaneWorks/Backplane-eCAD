// Memory that is never handed out again, in the order it is asked for: cc -O1 -fno-builtin -shared -fPIC, then LD_PRELOAD.
// KiCad lists some things by where they are in memory. With this that is the order in which they were made.
#define _GNU_SOURCE
#include <errno.h>
#include <stdatomic.h>
#include <stddef.h>
#include <string.h>
#include <sys/mman.h>

#define ROOM ( 7UL << 30 )
static char* _Atomic base;
static _Atomic int   begun;
static _Atomic size_t used;

static void* take( size_t n, size_t align )
{
    if( !base )
    {
        int none = 0;
        if( atomic_compare_exchange_strong( &begun, &none, 1 ) )
            base = mmap( 0, ROOM, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0 );
        while( !base ) {}
    }
    if( align < 16 ) align = 16;
    if( n > ROOM ) { errno = ENOMEM; return 0; }
    size_t from = atomic_fetch_add( &used, n + align + 16 );
    size_t at = ( from + 16 + align - 1 ) & ~( align - 1 );
    if( at + n > ROOM ) { errno = ENOMEM; return 0; }
    ( (size_t*) ( base + at ) )[-1] = n;
    return base + at;
}

void*  malloc( size_t n ) { return take( n, 16 ); }
void   free( void* p ) { (void) p; }
void*  calloc( size_t a, size_t b ) { return b && a > ROOM / b ? 0 : take( a * b, 16 ); }
void*  memalign( size_t align, size_t n ) { return take( n, align ); }
void*  aligned_alloc( size_t align, size_t n ) { return take( n, align ); }
int    posix_memalign( void** p, size_t align, size_t n ) { *p = take( n, align ); return *p ? 0 : ENOMEM; }
size_t malloc_usable_size( void* p ) { return p ? ( (size_t*) p )[-1] : 0; }

void* realloc( void* p, size_t n )
{
    if( p && malloc_usable_size( p ) >= n ) return p;
    void* q = take( n, 16 );
    if( p && q ) memcpy( q, p, malloc_usable_size( p ) );
    return q;
}
