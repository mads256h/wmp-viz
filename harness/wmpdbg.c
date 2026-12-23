/* wmpdbg: runs the real Windows Media Player under a tiny debugger and logs what the
 * player core does with its Spectrum Analyzer DMO (docs/re/wmp-spectrum.md):
 *
 *   L  set latency  (IWMPSpectrumAnalyzer method 1, 0x4b7e1b4e): ms, caller
 *   G  GetTimedLevel (0x4b723391) after GetTime: clock, latency, the frames' times
 *   I  ProcessInput (IMediaObject, 0x4b5d0092): flags, timestamp, length
 *
 * Each line starts with the debugger's GetTickCount in ms. Times are 100 ns units.
 *
 *   wmpdbg OUT.txt SECONDS WMPLAYER.EXE [ARGS...]
 *
 * Built with mingw (make -C harness), run in an XP VM; it plays a file, so the VM's
 * audio should be muted. */
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define WMP_BASE 0x4b5b0000u
enum { BP_LATENCY, BP_GETLATENCY, BP_TIMED, BP_INPUT, NBP };
static const DWORD bp_rva[NBP] = {0x4b7e1b4e - WMP_BASE, 0x4b7e1b15 - WMP_BASE, 0x4b723444 - WMP_BASE,
                                  0x4b5d0092 - WMP_BASE};
static DWORD bp_addr[NBP];
static BYTE bp_orig[NBP];
static int bp_set;
static HANDLE proc;
static DWORD wmp_base;
static FILE *out;

/* step: the breakpoint this thread is stepping over (to re-arm), or -1. */
typedef struct { DWORD id; HANDLE h; int step; } Thread;
static Thread threads[512];
static int nthreads;
static Thread *thread(DWORD id) {
    for (int i = 0; i < nthreads; i++) if (threads[i].id == id) return &threads[i];
    return NULL;
}

static DWORD rd32(DWORD a) { DWORD v = 0; ReadProcessMemory(proc, (void *)a, &v, 4, NULL); return v; }
static LONGLONG rd64(DWORD a) { LONGLONG v = 0; ReadProcessMemory(proc, (void *)a, &v, 8, NULL); return v; }
static void wr8(DWORD a, BYTE b) {
    DWORD old;
    VirtualProtectEx(proc, (void *)a, 1, PAGE_EXECUTE_READWRITE, &old);
    WriteProcessMemory(proc, (void *)a, &b, 1, NULL);
    VirtualProtectEx(proc, (void *)a, 1, old, &old);
    FlushInstructionCache(proc, (void *)a, 1);
}
/* A return address as module-relative text: wmp.dll addresses at their preferred base. */
static const char *where(DWORD a) {
    static char buf[4][64];
    static int k;
    char *s = buf[k++ & 3];
    if (a - wmp_base < 0x01000000) snprintf(s, 64, "wmp+%08lx", (unsigned long)(a - wmp_base + WMP_BASE));
    else snprintf(s, 64, "%08lx", (unsigned long)a);
    return s;
}

static void on_break(int bp, CONTEXT *c) {
    DWORD esp = c->Esp, now = GetTickCount();
    switch (bp) {
    case BP_LATENCY: {
        DWORD ret = rd32(esp), self = rd32(esp + 4), ms = rd32(esp + 8);
        fprintf(out, "%lu L this=%08lx ms=%ld caller=%s stack:", now, self, (long)ms, where(ret));
        /* A few more return-address candidates further up the stack. */
        for (int i = 3, n = 0; i < 64 && n < 6; i++) {
            DWORD v = rd32(esp + 4 * i);
            if (v - wmp_base < 0x01000000) { fprintf(out, " %s", where(v)); n++; }
        }
        fprintf(out, "\n");
        break;
    }
    case BP_GETLATENCY:
        fprintf(out, "%lu g this=%08lx caller=%s\n", now, rd32(esp + 4), where(rd32(esp)));
        break;
    case BP_TIMED: {
        DWORD obj = c->Esi;
        LONGLONG t = rd64(esp + 0x14), lat = rd64(obj + 0x18);
        fprintf(out, "%lu G this=%08lx clock=%lld latency=%lld frames:", now, obj, t, lat);
        int n = 0;
        for (DWORD f = rd32(obj + 0x38); f && n < 40; f = rd32(f + 0x1818), n++)
            fprintf(out, " %lld", rd64(f + 0x1010));
        fprintf(out, "\n");
        break;
    }
    case BP_INPUT:
        fprintf(out, "%lu I this=%08lx flags=%lx ts=%lld len=%lld caller=%s\n", now, rd32(esp + 4), rd32(esp + 0x10),
                rd64(esp + 0x14), rd64(esp + 0x1c), where(rd32(esp)));
        break;
    }
}

int main(int argc, char **argv) {
    if (argc < 4) { fprintf(stderr, "usage: wmpdbg OUT.txt SECONDS WMPLAYER.EXE [ARGS...]\n"); return 2; }
    out = fopen(argv[1], "w");
    if (!out) return 1;
    DWORD seconds = (DWORD)atoi(argv[2]);
    char cmd[4096];
    snprintf(cmd, sizeof cmd, "\"%s\"", argv[3]);
    for (int i = 4; i < argc; i++) {
        strncat(cmd, " \"", sizeof cmd - strlen(cmd) - 1);
        strncat(cmd, argv[i], sizeof cmd - strlen(cmd) - 1);
        strncat(cmd, "\"", sizeof cmd - strlen(cmd) - 1);
    }
    STARTUPINFOA si = {sizeof si};
    si.lpDesktop = "winsta0\\default";
    PROCESS_INFORMATION pi;
    if (!CreateProcessA(NULL, cmd, NULL, NULL, FALSE, DEBUG_ONLY_THIS_PROCESS, NULL, NULL, &si, &pi)) {
        fprintf(out, "CreateProcess failed: %lu\n", GetLastError());
        return 1;
    }
    proc = pi.hProcess;
    fprintf(out, "%lu start %s\n", GetTickCount(), cmd);
    DWORD start = GetTickCount();
    int killed = 0;
    for (;;) {
        DEBUG_EVENT ev;
        if (!WaitForDebugEvent(&ev, 500)) {
            if (!killed && GetTickCount() - start > seconds * 1000) { TerminateProcess(proc, 0); killed = 1; }
            continue;
        }
        if (!killed && GetTickCount() - start > seconds * 1000) { TerminateProcess(proc, 0); killed = 1; }
        DWORD cont = DBG_CONTINUE;
        switch (ev.dwDebugEventCode) {
        case CREATE_PROCESS_DEBUG_EVENT:
            threads[nthreads++] = (Thread){ev.dwThreadId, ev.u.CreateProcessInfo.hThread, -1};
            if (ev.u.CreateProcessInfo.hFile) CloseHandle(ev.u.CreateProcessInfo.hFile);
            break;
        case CREATE_THREAD_DEBUG_EVENT:
            if (nthreads < 512) threads[nthreads++] = (Thread){ev.dwThreadId, ev.u.CreateThread.hThread, -1};
            break;
        case EXIT_THREAD_DEBUG_EVENT:
            for (int i = 0; i < nthreads; i++)
                if (threads[i].id == ev.dwThreadId) threads[i] = threads[--nthreads];
            break;
        case LOAD_DLL_DEBUG_EVENT: {
            char name[MAX_PATH] = "";
            DWORD base = (DWORD)ev.u.LoadDll.lpBaseOfDll;
            /* Recognise wmp.dll by its export directory's name. */
            IMAGE_DOS_HEADER dos;
            IMAGE_NT_HEADERS nt;
            ReadProcessMemory(proc, (void *)base, &dos, sizeof dos, NULL);
            ReadProcessMemory(proc, (void *)(base + dos.e_lfanew), &nt, sizeof nt, NULL);
            DWORD exp = nt.OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_EXPORT].VirtualAddress;
            if (exp) {
                IMAGE_EXPORT_DIRECTORY ed;
                ReadProcessMemory(proc, (void *)(base + exp), &ed, sizeof ed, NULL);
                ReadProcessMemory(proc, (void *)(base + ed.Name), name, sizeof name - 1, NULL);
            }
            if (ev.u.LoadDll.hFile) CloseHandle(ev.u.LoadDll.hFile);
            if (!_stricmp(name, "wmp.dll") && !bp_set) {
                wmp_base = base;
                fprintf(out, "%lu wmp.dll at %08lx (size %08lx)\n", GetTickCount(), base, nt.OptionalHeader.SizeOfImage);
                for (int i = 0; i < NBP; i++) {
                    bp_addr[i] = base + bp_rva[i];
                    ReadProcessMemory(proc, (void *)bp_addr[i], &bp_orig[i], 1, NULL);
                    wr8(bp_addr[i], 0xcc);
                }
                bp_set = 1;
            }
            break;
        }
        case UNLOAD_DLL_DEBUG_EVENT:
            if ((DWORD)ev.u.UnloadDll.lpBaseOfDll == wmp_base && bp_set) {
                fprintf(out, "%lu wmp.dll unloaded\n", GetTickCount());
                bp_set = 0;
            }
            break;
        case EXCEPTION_DEBUG_EVENT: {
            EXCEPTION_RECORD *er = &ev.u.Exception.ExceptionRecord;
            DWORD a = (DWORD)er->ExceptionAddress;
            Thread *t = thread(ev.dwThreadId);
            if (er->ExceptionCode == EXCEPTION_BREAKPOINT && bp_set && t) {
                int bp = -1;
                for (int i = 0; i < NBP; i++) if (a == bp_addr[i]) bp = i;
                if (bp >= 0) {
                    CONTEXT c = {.ContextFlags = CONTEXT_FULL};
                    GetThreadContext(t->h, &c);
                    on_break(bp, &c);
                    /* Step over the original instruction, then re-arm. */
                    wr8(bp_addr[bp], bp_orig[bp]);
                    c.Eip = a;
                    c.EFlags |= 0x100;
                    SetThreadContext(t->h, &c);
                    t->step = bp;
                    break;
                }
            }
            if (er->ExceptionCode == EXCEPTION_SINGLE_STEP && t && t->step >= 0) {
                if (bp_set) wr8(bp_addr[t->step], 0xcc);
                t->step = -1;
                break;
            }
            if (er->ExceptionCode == EXCEPTION_BREAKPOINT) break; /* the loader's initial break */
            if (ev.u.Exception.dwFirstChance) cont = DBG_EXCEPTION_NOT_HANDLED;
            else fprintf(out, "%lu exception %08lx at %s (second chance)\n", GetTickCount(), er->ExceptionCode, where(a));
            break;
        }
        case EXIT_PROCESS_DEBUG_EVENT:
            fprintf(out, "%lu exit %lu\n", GetTickCount(), ev.u.ExitProcess.dwExitCode);
            fclose(out);
            return 0;
        }
        fflush(out);
        ContinueDebugEvent(ev.dwProcessId, ev.dwThreadId, cont);
    }
}
