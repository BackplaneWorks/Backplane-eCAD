/* A client that connects before the server waits for one is still accepted, and so is the next.
 * One that is gone again by then does not keep the server from taking others.
 * Windows only. Build and run:
 *   x86_64-w64-mingw32-gcc -O1 -o winpipe_race.exe test/winpipe_race.c && winpipe_race.exe
 */
#include <stdio.h>
#include <windows.h>

static int early; /* 1: a client comes in the gap, 2: it also leaves again */
static char early_name[512];
static HANDLE early_client = INVALID_HANDLE_VALUE;

static HANDLE connect_client(const char *name) {
    return CreateFileA(name, GENERIC_READ | GENERIC_WRITE, 0, NULL, OPEN_EXISTING, 0, NULL);
}

/* Lets a client in between CreateNamedPipe and ConnectNamedPipe. */
static BOOL connect_late(HANDLE pipe, OVERLAPPED *ov) {
    if (early) {
        HANDLE c = connect_client(early_name);
        if (early == 2) CloseHandle(c);
        else early_client = c;
        early = 0;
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
    early = 2; /* gone again while the next pipe is made */
    HANDLE fourth = connect_client(early_name);
    int64_t d = accept_within(l, 100);
    bad += talk("a client before one that left at once", fourth, d);
    HANDLE fifth = connect_client(early_name);
    bad += talk("a client after one that left at once", fifth, accept_within(l, 100));

    snprintf(name + strlen(name), 8, "-b");
    strcat(early_name, "-b");
    early = 2; /* gone again while the server starts */
    int64_t m = kb_winpipe_listen((const uint8_t *)name, strlen(name));
    HANDLE sixth = m ? connect_client(early_name) : INVALID_HANDLE_VALUE;
    bad += talk("a server whose first client left at once", sixth, m ? accept_within(m, 100) : 0);
    return bad != 0;
}
