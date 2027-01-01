/* A client that connects before the server waits for one is still accepted, and so is the next.
 * Windows only. Build and run:
 *   x86_64-w64-mingw32-gcc -O1 -o winpipe_race.exe test/winpipe_race.c && winpipe_race.exe
 */
#include <stdio.h>
#include <windows.h>

static int early;
static char early_name[512];
static HANDLE early_client = INVALID_HANDLE_VALUE;

static HANDLE connect_client(const char *name) {
    return CreateFileA(name, GENERIC_READ | GENERIC_WRITE, 0, NULL, OPEN_EXISTING, 0, NULL);
}

/* Lets a client in between CreateNamedPipe and ConnectNamedPipe. */
static BOOL connect_late(HANDLE pipe, OVERLAPPED *ov) {
    if (early) {
        early = 0;
        early_client = connect_client(early_name);
    }
    return ConnectNamedPipe(pipe, ov);
}

#define ConnectNamedPipe connect_late
#include "../pkg/kicad_ipc_server/winpipe.c"
#undef ConnectNamedPipe

static int64_t accept_within(int64_t listener, int tries) {
    for (int i = 0; i < tries; i++) {
        int64_t c = kb_winpipe_accept(listener);
        if (c != 0) return c;
        Sleep(1);
    }
    return 0;
}

static int talk(const char *what, HANDLE client, int64_t server) {
    DWORD n = 0;
    uint8_t got[4] = {0};
    int ok = client != INVALID_HANDLE_VALUE && server > 0 && WriteFile(client, "ping", 4, &n, NULL);
    for (int i = 0; ok && i < 1000; i++) {
        int64_t r = kb_winpipe_recv(server, got, 4);
        if (r == 4) break;
        if (r < 0 || i == 999) ok = 0;
        Sleep(1);
    }
    ok = ok && memcmp(got, "ping", 4) == 0;
    printf("%s %s\n", ok ? "ok  " : "FAIL", what);
    return !ok;
}

int main(void) {
    int bad = 0;
    setvbuf(stdout, NULL, _IONBF, 0);
    char name[128];
    snprintf(name, sizeof name, "backplane-race-%lu", GetCurrentProcessId());
    snprintf(early_name, sizeof early_name, "\\\\.\\pipe\\%s", name);

    early = 1; /* while the server starts */
    int64_t l = kb_winpipe_listen((const uint8_t *)name, strlen(name));
    HANDLE first = early_client;
    early = 1; /* while the server makes the next pipe, in accept */
    int64_t a = accept_within(l, 100);
    bad += talk("a client that came while the server started", first, a);
    HANDLE second = early_client == first ? connect_client(early_name) : early_client;
    early = 0;
    int64_t b = accept_within(l, 100);
    bad += talk("a client that came while the next pipe was made", second, b);
    HANDLE third = connect_client(early_name);
    int64_t c = accept_within(l, 100);
    bad += talk("a client that came while the server waited", third, c);
    return bad != 0;
}
