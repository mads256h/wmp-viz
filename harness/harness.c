/*
 * Reference harness for the original WMP9 visualization DLLs.
 *
 * Loads a visualization DLL (mpvis.dll, wmp.dll, ...), instantiates the
 * effect via DllGetClassObject, and calls IWMPEffects::Render() into a
 * memory DC once per frame with deterministic audio input and a virtual
 * clock.  Every frame is dumped so a reimplementation can be diffed against
 * it pixel for pixel.
 *
 * Determinism: the DLL's imports of time/srand/rand and all clock functions
 * are redirected (IAT patching) to a seeded MSVC-compatible LCG and a
 * virtual clock that advances a fixed amount per frame.
 *
 * Output directory contents:
 *   frames.raw   W*H*4 bytes per frame, BGRX, top-down (what Render drew)
 *   levels.raw   4096 bytes per frame: frequency[2][1024], waveform[2][1024]
 *   zoom.raw     (Alchemy) 16 bytes per frame: RenderData's RECT at +0x48, which
 *                BassBounce writes and nothing in WMP9 reads, so frames can't show it
 *   trace.txt    one line per frame: frame, virtual ms, HRESULT, rand calls
 *   rand.txt     (--trace-rand) every rand()/srand() call with caller RVA
 *   meta.txt     run parameters, effect title, presets
 *   frame_NNNNN.bmp  every --bmp-every frames, for viewing
 */
#include <windows.h>
#include <objbase.h>
#include <oleauto.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>
#include "wmpeffects.h"

/* ------------------------------------------------------------------------ */
/* Known visualizations                                                      */

/* creator: for wmp.dll, whose DllGetClassObject refuses these CLSIDs, the ATL object map's
 * CreateInstance (table at 0x4b9b1b98: CLSID*, creator, UpdateRegistry), called directly. */
/* fx_off: where IWMPEffects sits in the object (whose +0 is the property interface --set calls),
 * when known. */
typedef struct { const char *name; const char *dll; CLSID clsid; DWORD creator; int fx_off; } KnownVis;

static const KnownVis g_known[] = {
    {"alchemy",   "mpvis.dll", {0x0AA02E8D, 0xF851, 0x4CB0, {0x9F, 0x64, 0xBB, 0xA9, 0xBE, 0x7A, 0x98, 0x3D}}},
    {"bars",      "wmp.dll",   {0x48501FF0, 0xF6A9, 0x11D2, {0x94, 0x35, 0x00, 0xA0, 0xC9, 0x2A, 0x2F, 0x2D}}, 0x4b8cb3ea, 0x10},
    {"spikes",    "wmp.dll",   {0x4B657E70, 0x08EF, 0x11D3, {0x94, 0x47, 0x00, 0xA0, 0xC9, 0x2A, 0x2F, 0x2D}}, 0x4b8d45a7, 0x4},
    {"particle",  "wmp.dll",   {0x61180810, 0xEF20, 0x11D2, {0x94, 0x31, 0x00, 0xA0, 0xC9, 0x2A, 0x2F, 0x2D}}, 0x4b8cd670, 0x4},
    {"ambience",  "wmp.dll",   {0x9CA6AD35, 0xA548, 0x4C7B, {0x8E, 0x0A, 0xEF, 0x29, 0x74, 0x8F, 0xAA, 0x16}}, 0x4b63aa69},
    {"plenoptic", "wmp.dll",   {0x607C27E9, 0xAB27, 0x11D3, {0xA1, 0x16, 0xA0, 0xEA, 0x50, 0xC1, 0x08, 0x01}}, 0x4b8ced34},
    {"battery",   "wmp.dll",   {0x8D2A317B, 0xD98B, 0x4EFA, {0x89, 0xD6, 0xE4, 0x9F, 0x0A, 0xCF, 0x98, 0xA1}}, 0x4b8bf269},
};

/* ------------------------------------------------------------------------ */
/* Options                                                                   */

static struct {
    const char *vis;          /* name from g_known */
    const char *dll;          /* override DLL path */
    const char *out;
    const char *levels;       /* input levels file, else synthetic */
    const char *crt;          /* native msvcrt.dll to bind the DLL to */
    const char *cpu;          /* Alchemy CPU path: sse|mmx|nommx|host */
    const char *effects;      /* Alchemy: comma-separated registry indices to keep */
    const char *setters;      /* OFF=VAL[,..]: wmp.dll property setters to call after the preset */
    const char *peek;         /* OFF:LEN[,OFF:LEN..]: interface-relative bytes dumped after each frame */
    const char *states;       /* F:S[,F:S..]: from frame F on, TimedLevel.state is S */
    const char *switches;     /* F:P[,F:P..]: SetCurrentPreset(P) before frame F */
    const char *resolutions;  /* F:R[,F:R..]: Battery's SetResolution(R) before frame F */
    unsigned fpucw;           /* x87 control word to render with */
    int frames, width, height, preset, bmp_every, trace_rand, alchemy_check, paint, channels, repeat_every;
    int hash_frames;
    double fps;
    unsigned seed;
} opt = {
    /* Named, so adding a field can't shift the defaults (it once did). */
    .vis = "alchemy",
    .out = "out",
    .fpucw = 0x027F,
    .frames = 300,
    .width = 384,
    .height = 288,
    .preset = -1,
    .channels = 2,
    .bmp_every = 30,
    .fps = 30.0,
    .seed = 12345,
};

/* ------------------------------------------------------------------------ */
/* Deterministic environment (IAT hooks)                                     */

static HMODULE g_mod;
static int g_frame;
static DWORD g_vt_ms;             /* virtual time in ms */
static const DWORD VT_BASE_MS = 1000000;
/* msvcrt's per-thread rand state starts at 1. Alchemy calls rand() before its
 * own srand(time(NULL)) (effect constructors randomize themselves), so the
 * initial state is observable. In real WMP it depends on whatever else used
 * rand() on that thread first; a fresh thread's 1 is the reproducible choice. */
static unsigned long g_holdrand = 1;
static unsigned long g_rand_calls;
static FILE *g_randlog;

static void set_clock(int frame) {
    g_frame = frame;
    g_vt_ms = VT_BASE_MS + (DWORD)((double)frame * 1000.0 / opt.fps);
}

static DWORD caller_rva(void *ret) { return (DWORD)((char *)ret - (char *)g_mod); }

/* Writes up to `max` return-address RVAs above our caller to the rand log, comma
 * separated, by walking the EBP chain. The visualization DLLs are built with frame
 * pointers (hotpatch prologues), which is good enough to tell which scheduler or
 * effect method a rand() call came from. Stops at the first frame outside the
 * module or outside the thread's stack. */
static void log_callchain(void **fp, int max) {
    NT_TIB *tib = (NT_TIB *)NtCurrentTeb();
    char *lo = (char *)tib->StackLimit, *hi = (char *)tib->StackBase;
    const char *sep = "";
    for (int i = 0; i < max; i++) {
        void **next = (void **)fp[0];
        if ((char *)next <= (char *)fp || (char *)next < lo || (char *)next + 8 > hi) break;
        fp = next;
        DWORD rva = caller_rva(fp[1]);
        if (rva >= 0x01000000) break;   /* left the module */
        fprintf(g_randlog, "%s%08lx", sep, rva);
        sep = ",";
    }
    if (!*sep) fputc('-', g_randlog);
}

static int __cdecl __attribute__((noinline)) h_rand(void) {
    g_holdrand = g_holdrand * 214013UL + 2531011UL;
    int v = (int)((g_holdrand >> 16) & 0x7fff);
    g_rand_calls++;
    if (g_randlog) {
        fprintf(g_randlog, "%d rand %08lx %d ", g_frame, caller_rva(__builtin_return_address(0)), v);
        log_callchain((void **)__builtin_frame_address(0), 8);
        fputc('\n', g_randlog);
    }
    return v;
}
static void __cdecl h_srand(unsigned s) {
    if (g_randlog)
        fprintf(g_randlog, "%d srand %08lx %u\n", g_frame, caller_rva(__builtin_return_address(0)), s);
    g_holdrand = s;
}
/* msvcrt.dll's `time` uses a 32-bit time_t. */
static long __cdecl h_time(long *t) { long v = (long)opt.seed; if (t) *t = v; return v; }
static DWORD WINAPI h_timeGetTime(void) { return g_vt_ms; }
static DWORD WINAPI h_GetTickCount(void) { return g_vt_ms; }
static BOOL WINAPI h_QPF(LARGE_INTEGER *f) { f->QuadPart = 1000000; return TRUE; }
static BOOL WINAPI h_QPC(LARGE_INTEGER *c) { c->QuadPart = (LONGLONG)g_vt_ms * 1000; return TRUE; }
static void WINAPI h_GetSystemTimeAsFileTime(FILETIME *ft) {
    ULONGLONG v = 126000000000000000ULL + (ULONGLONG)g_vt_ms * 10000ULL;
    ft->dwLowDateTime = (DWORD)v; ft->dwHighDateTime = (DWORD)(v >> 32);
}

/* XP's StretchBlt (COLORONCOLOR) picks, along each axis, source pixel
 * floor((2i + 1) * s / 2d) for destination pixel i, or copies straight across when the
 * sizes differ by exactly one (measured with stretch_probe.c; wmpvis_core::gdi). Wine's
 * picks others, so under Wine the visualization's StretchBlt is done this way: column
 * by column, then row by row, with 1:1 BitBlts (which Wine does as XP does, palette
 * conversion included). Anything else goes to the real StretchBlt. */
static int xp_stretch_index(int i, int s, int d) {
    if (s - d == 1 || d - s == 1) return i < s ? i : s - 1;
    return (int)(((long long)(2 * i + 1) * s) / (2LL * d));
}
static BOOL WINAPI h_StretchBlt(HDC dst, int dx, int dy, int dw, int dh, HDC src, int sx, int sy, int sw, int sh,
                                DWORD rop) {
    int mode = GetStretchBltMode(dst);
    if (rop != SRCCOPY || mode == HALFTONE || dw <= 0 || dh <= 0 || sw <= 0 || sh <= 0 || (dw == sw && dh == sh))
        return StretchBlt(dst, dx, dy, dw, dh, src, sx, sy, sw, sh, rop);
    HDC tmp = CreateCompatibleDC(dst);
    HBITMAP bm = CreateCompatibleBitmap(dst, dw, sh);
    HGDIOBJ old = SelectObject(tmp, bm);
    BOOL ok = TRUE;
    for (int x = 0; x < dw; x++) ok &= BitBlt(tmp, x, 0, 1, sh, src, sx + xp_stretch_index(x, sw, dw), sy, SRCCOPY);
    for (int y = 0; y < dh; y++) ok &= BitBlt(dst, dx, dy + y, dw, 1, tmp, 0, xp_stretch_index(y, sh, dh), SRCCOPY);
    SelectObject(tmp, old);
    DeleteObject(bm);
    DeleteDC(tmp);
    return ok;
}

typedef struct { const char *dll, *name; void *fn; int patched; } Hook;
static Hook g_hooks[] = {
    {"msvcrt.dll",   "rand",                    h_rand},
    {"msvcrt.dll",   "srand",                   h_srand},
    {"msvcrt.dll",   "time",                    h_time},
    {"winmm.dll",    "timeGetTime",             h_timeGetTime},
    {"kernel32.dll", "GetTickCount",            h_GetTickCount},
    {"kernel32.dll", "QueryPerformanceFrequency", h_QPF},
    {"kernel32.dll", "QueryPerformanceCounter", h_QPC},
    {"kernel32.dll", "GetSystemTimeAsFileTime", h_GetSystemTimeAsFileTime},
    /* Under Wine only (set in main): on a real XP its own StretchBlt is the reference. */
    {"gdi32.dll",    "StretchBlt",              NULL},
};
#define NHOOKS (sizeof g_hooks / sizeof g_hooks[0])

/* Resolve the imports of a module mapped with DONT_RESOLVE_DLL_REFERENCES,
 * binding msvcrt.dll to `crt` instead of Wine's builtin, then run DllMain.
 * Wine's own DLLs need the builtin msvcrt, so it can't be swapped
 * process-wide. */
static int load_with_crt(HMODULE mod, HMODULE crt) {
    BYTE *base = (BYTE *)mod;
    IMAGE_NT_HEADERS *nt = (IMAGE_NT_HEADERS *)(base + ((IMAGE_DOS_HEADER *)base)->e_lfanew);
    IMAGE_DATA_DIRECTORY dir = nt->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT];
    for (IMAGE_IMPORT_DESCRIPTOR *d = (IMAGE_IMPORT_DESCRIPTOR *)(base + dir.VirtualAddress); dir.VirtualAddress && d->Name; d++) {
        const char *dll = (const char *)(base + d->Name);
        HMODULE dep = !_stricmp(dll, "msvcrt.dll") ? crt : LoadLibraryA(dll);
        if (!dep) { fprintf(stderr, "cannot load %s\n", dll); return 0; }
        /* Always use the name table: the IAT holds addresses bound to XP's DLLs. */
        IMAGE_THUNK_DATA *names = (IMAGE_THUNK_DATA *)(base + d->OriginalFirstThunk);
        IMAGE_THUNK_DATA *iat = (IMAGE_THUNK_DATA *)(base + d->FirstThunk);
        for (; names->u1.AddressOfData; names++, iat++) {
            const char *fn = IMAGE_SNAP_BY_ORDINAL(names->u1.Ordinal)
                ? (const char *)(DWORD_PTR)IMAGE_ORDINAL(names->u1.Ordinal)
                : (const char *)((IMAGE_IMPORT_BY_NAME *)(base + names->u1.AddressOfData))->Name;
            /* Debug aid: WMPVIZ_CRT_BUILTIN=f1,f2 binds those msvcrt functions to
             * Wine's builtin instead, to find which ones change the output. */
            HMODULE src = dep;
            const char *only = getenv("WMPVIZ_CRT_BUILTIN");
            if (dep == crt && only && !IMAGE_SNAP_BY_ORDINAL(names->u1.Ordinal)) {
                char list[512];
                snprintf(list, sizeof list, ",%s,", only);
                char key[128];
                snprintf(key, sizeof key, ",%s,", fn);
                if (strstr(list, key)) src = GetModuleHandleA("msvcrt.dll");
            }
            FARPROC p = GetProcAddress(src, fn);
            if (!p) {
                if (IMAGE_SNAP_BY_ORDINAL(names->u1.Ordinal)) fprintf(stderr, "unresolved %s!#%u\n", dll, (unsigned)(DWORD_PTR)fn);
                else fprintf(stderr, "unresolved %s!%s\n", dll, fn);
                return 0;
            }
            DWORD old;
            VirtualProtect(&iat->u1.Function, sizeof(void *), PAGE_READWRITE, &old);
            iat->u1.Function = (DWORD_PTR)p;
            VirtualProtect(&iat->u1.Function, sizeof(void *), old, &old);
        }
    }
    return 1;
}

static void patch_iat(HMODULE mod) {
    BYTE *base = (BYTE *)mod;
    IMAGE_NT_HEADERS *nt = (IMAGE_NT_HEADERS *)(base + ((IMAGE_DOS_HEADER *)base)->e_lfanew);
    IMAGE_DATA_DIRECTORY dir = nt->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT];
    if (!dir.VirtualAddress) return;
    for (IMAGE_IMPORT_DESCRIPTOR *d = (IMAGE_IMPORT_DESCRIPTOR *)(base + dir.VirtualAddress); d->Name; d++) {
        const char *dll = (const char *)(base + d->Name);
        IMAGE_THUNK_DATA *names = (IMAGE_THUNK_DATA *)(base + (d->OriginalFirstThunk ? d->OriginalFirstThunk : d->FirstThunk));
        IMAGE_THUNK_DATA *iat = (IMAGE_THUNK_DATA *)(base + d->FirstThunk);
        for (; names->u1.AddressOfData; names++, iat++) {
            if (IMAGE_SNAP_BY_ORDINAL(names->u1.Ordinal)) continue;
            const char *fn = (const char *)((IMAGE_IMPORT_BY_NAME *)(base + names->u1.AddressOfData))->Name;
            for (size_t i = 0; i < NHOOKS; i++) {
                if (!g_hooks[i].fn || _stricmp(dll, g_hooks[i].dll) || strcmp(fn, g_hooks[i].name)) continue;
                DWORD old;
                VirtualProtect(&iat->u1.Function, sizeof(void *), PAGE_READWRITE, &old);
                iat->u1.Function = (DWORD_PTR)g_hooks[i].fn;
                VirtualProtect(&iat->u1.Function, sizeof(void *), old, &old);
                g_hooks[i].patched++;
            }
        }
    }
}

/* ------------------------------------------------------------------------ */
/* Audio input                                                               */

/* Private LCG so synthetic noise never touches the hooked rand() state. */
static unsigned long g_noise = 1;
static int noise(int range) {
    g_noise = g_noise * 1103515245UL + 12345UL;
    return (int)((g_noise >> 16) % (unsigned)range);
}

static unsigned char clamp_u8(double v) { return v < 0 ? 0 : v > 255 ? 255 : (unsigned char)v; }

/* Deterministic, music-like input: a moving tone pair, a 120 BPM kick,
 * and some noise.  Only its bytes matter (they're saved to levels.raw). */
static void synth_levels(int frame, TimedLevel *tl) {
    const double PI = 3.14159265358979323846;
    double t = frame / opt.fps;
    double beat_phase = fmod(t, 0.5);
    double kick = exp(-beat_phase / 0.08);
    for (int ch = 0; ch < 2; ch++) {
        double f1 = 110.0 + 55.0 * sin(t * 0.7 + ch);
        double f2 = 660.0 * (1.0 + 0.5 * sin(t * 0.23));
        for (int i = 0; i < SA_BUFFER_SIZE; i++) {
            double s = i / 44100.0;
            double w = 0.40 * sin(2 * PI * f1 * s + t * 3.0 + ch)
                     + 0.20 * sin(2 * PI * f2 * s)
                     + 0.35 * kick * sin(2 * PI * 55.0 * s)
                     + (noise(41) - 20) / 400.0;
            tl->waveform[ch][i] = clamp_u8(128.0 + 127.0 * w);

            double centre = 40.0 + 30.0 * sin(t * 0.5 + ch);
            double v = 210.0 * exp(-i / 50.0) * (0.55 + 0.45 * kick)
                     + 90.0 * exp(-((i - centre) * (i - centre)) / 300.0)
                     + 60.0 * exp(-((i - f2 / 21.5) * (i - f2 / 21.5)) / 80.0)
                     + noise(18);
            tl->frequency[ch][i] = clamp_u8(v);
        }
    }
}

/* ------------------------------------------------------------------------ */
/* Output helpers                                                            */

static FILE *open_out(const char *name, const char *mode) {
    char path[MAX_PATH];
    snprintf(path, sizeof path, "%s\\%s", opt.out, name);
    FILE *f = fopen(path, mode);
    if (!f) { fprintf(stderr, "cannot open %s\n", path); exit(1); }
    return f;
}

static void write_bmp(int frame, const void *bits) {
    char name[64];
    snprintf(name, sizeof name, "frame_%05d.bmp", frame);
    FILE *f = open_out(name, "wb");
    DWORD img = (DWORD)opt.width * opt.height * 4;
    BITMAPFILEHEADER fh = {0x4D42, sizeof(fh) + sizeof(BITMAPINFOHEADER) + img, 0, 0, sizeof(fh) + sizeof(BITMAPINFOHEADER)};
    BITMAPINFOHEADER ih = {sizeof ih, opt.width, -opt.height, 1, 32, BI_RGB, img, 2835, 2835, 0, 0};
    fwrite(&fh, sizeof fh, 1, f);
    fwrite(&ih, sizeof ih, 1, f);
    fwrite(bits, img, 1, f);
    fclose(f);
}

static void print_bstr(FILE *f, const char *label, BSTR s) {
    fprintf(f, "%s", label);
    for (UINT i = 0; s && i < SysStringLen(s); i++) fputc(s[i] < 128 ? (char)s[i] : '?', f);
    fputc('\n', f);
}

/* Alchemy keeps its framebuffer in a CToleranceSurface (32-bit XRGB).
 * Offsets from CToleranceVis::Render / CToleranceSurface::CreateSurface. */
static int alchemy_surface_diff(IWMPEffects2 *fx, const DWORD *dib) {
    BYTE *surf = *(BYTE **)((BYTE *)fx + 0x98);
    if (!surf) return -1;
    int w = *(int *)(surf + 0x1c), h = *(int *)(surf + 0x20);
    const DWORD *bits = *(const DWORD **)(surf + 0x70);
    if (!bits || w != opt.width || h != opt.height) return -2;
    int diff = 0;
    for (int i = 0; i < w * h; i++) diff += (bits[i] & 0xffffff) != (dib[i] & 0xffffff);
    return diff;
}

/* Test pattern for --paint, so that effects which only move existing pixels
 * (Shift, Blur) have something to move. Must match wmpvis-refdiff's
 * `test_pattern`. */
static DWORD test_pattern(unsigned gen, unsigned surf, int x, int y, int w, int h) {
    DWORD v = (DWORD)x * 0x9E3779B1u + (DWORD)y * 0x85EBCA77u + gen * 0xC2B2AE3Du + surf * 0x27D4EB2Fu;
    v ^= v >> 15; v *= 0x2C1B3C6Du; v ^= v >> 12; v *= 0x297A2D39u; v ^= v >> 15;
    DWORD r = (DWORD)(x * 255 / w) ^ (v & 0x3f);
    DWORD g = (DWORD)(y * 255 / h) ^ ((v >> 8) & 0x3f);
    DWORD b = (v >> 16) & 0xff;
    return r << 16 | g << 8 | b;
}

/* Fills Alchemy's three surfaces (CToleranceRenderData +0x3c/+0x40/+0x44, in
 * that order) with the test pattern. */
static void alchemy_paint(IWMPEffects2 *fx, unsigned gen) {
    BYTE *rd = (BYTE *)fx + 0x5c;
    for (unsigned k = 0; k < 3; k++) {
        BYTE *surf = *(BYTE **)(rd + 0x3c + 4 * k);
        if (!surf) continue;
        int w = *(int *)(surf + 0x1c), h = *(int *)(surf + 0x20);
        DWORD *bits = *(DWORD **)(surf + 0x70);
        if (!bits) continue;
        for (int y = 0; y < h; y++)
            for (int x = 0; x < w; x++) bits[y * w + x] = test_pattern(gen, k, x, y, w, h);
    }
}

/* ------------------------------------------------------------------------ */

static void usage(void) {
    fprintf(stderr,
        "usage: harness [options]\n"
        "  --vis NAME        alchemy|bars|spikes|particle|ambience|plenoptic|battery (default alchemy)\n"
        "  --dll PATH        DLL to load (default: name from the table, next to the exe's cwd)\n"
        "  --out DIR         output directory (default out)\n"
        "  --frames N        frames to render (default 300)\n"
        "  --size WxH        render rect (default 384x288 = Alchemy's internal size)\n"
        "  --fps F           virtual frames per second (default 30)\n"
        "  --seed S          value returned by time(), i.e. the srand seed (default 12345)\n"
        "  --preset N        SetCurrentPreset(N) before rendering\n"
        "  --channels N      channel count passed to MediaInfo (default 2)\n"
        "  --repeat-every N  every Nth frame repeats the previous frame's time stamp\n"
        "  --states F:S,..   from frame F on, pass play state S (0 stopped, 1 paused, 2 playing)\n"
        "  --switch F:P,..   SetCurrentPreset(P) before rendering frame F\n"
        "  --resolution F:R,.. Battery only: SetResolution(R) (0 256x192, 1 384x288, 2 512x384) before\n"
        "                    frame F, after any --switch for that frame\n"
        "  --levels FILE     read 4096-byte level frames instead of synthesizing\n"
        "  --crt PATH        bind the DLL's msvcrt.dll imports to this (renamed) native msvcrt\n"
        "  --fpucw CW        x87 control word (default 0x027F, the Windows default)\n"
        "  --cpu PATH        Alchemy only: sse|mmx|nommx|host. Overrides the CPUID results Alchemy\n"
        "                    caches, selecting its SSE, MMX or plain C code paths (default sse)\n"
        "  --set OFF=VAL,..  wmp.dll only: call the property interface's (object + 0) method at\n"
        "                    vtable offset OFF with the 32-bit VAL (float bits for float setters)\n"
        "  --peek OFF:LEN,.. append these byte ranges of the effect object (offsets from the\n"
        "                    IWMPEffects pointer) to peek.raw after every frame\n"
        "  --effects LIST    Alchemy only: keep only these effects (registry indices, e.g. 0 or 0,3)\n"
        "                    by giving the others an unused type, so no render step selects them\n"
        "  --paint N         Alchemy only: before frames 1, 1+N, 1+2N, ... fill the front, back and\n"
        "                    third surfaces with a test pattern (for effects that only move pixels)\n"
        "  --bmp-every K     also write frame_NNNNN.bmp every K frames\n"
        "  --trace-rand      log every rand()/srand() call with caller RVA\n"
        "  --alchemy-check   compare Render's output with Alchemy's internal surface\n"
        "  --hash-frames     write frames.hash (each frame's 64-bit FNV-1a hash, in hex, a line\n"
        "                    each) instead of frames.raw: for runs on a real XP (harness/xp_check.py)\n");
    exit(2);
}

int main(int argc, char **argv) {
    /* Wine says so through ntdll's wine_get_version. */
    if (GetProcAddress(GetModuleHandleA("ntdll.dll"), "wine_get_version"))
        for (size_t i = 0; i < NHOOKS; i++)
            if (!strcmp(g_hooks[i].name, "StretchBlt")) g_hooks[i].fn = h_StretchBlt;
    for (int i = 1; i < argc; i++) {
        const char *a = argv[i];
        const char *v = i + 1 < argc ? argv[i + 1] : NULL;
        if (!strcmp(a, "--trace-rand")) { opt.trace_rand = 1; continue; }
        if (!strcmp(a, "--alchemy-check")) { opt.alchemy_check = 1; continue; }
        if (!strcmp(a, "--hash-frames")) { opt.hash_frames = 1; continue; }
        if (!v) usage();
        if (!strcmp(a, "--vis")) opt.vis = v;
        else if (!strcmp(a, "--dll")) opt.dll = v;
        else if (!strcmp(a, "--out")) opt.out = v;
        else if (!strcmp(a, "--levels")) opt.levels = v;
        else if (!strcmp(a, "--crt")) opt.crt = v;
        else if (!strcmp(a, "--cpu")) opt.cpu = v;
        else if (!strcmp(a, "--effects")) opt.effects = v;
        else if (!strcmp(a, "--peek")) opt.peek = v;
        else if (!strcmp(a, "--set")) opt.setters = v;
        else if (!strcmp(a, "--channels")) opt.channels = atoi(v);
        else if (!strcmp(a, "--repeat-every")) opt.repeat_every = atoi(v);
        else if (!strcmp(a, "--states")) opt.states = v;
        else if (!strcmp(a, "--switch")) opt.switches = v;
        else if (!strcmp(a, "--resolution")) opt.resolutions = v;
        else if (!strcmp(a, "--paint")) opt.paint = atoi(v);
        else if (!strcmp(a, "--fpucw")) opt.fpucw = (unsigned)strtoul(v, NULL, 0);
        else if (!strcmp(a, "--frames")) opt.frames = atoi(v);
        else if (!strcmp(a, "--fps")) opt.fps = atof(v);
        else if (!strcmp(a, "--seed")) opt.seed = (unsigned)strtoul(v, NULL, 0);
        else if (!strcmp(a, "--preset")) opt.preset = atoi(v);
        else if (!strcmp(a, "--bmp-every")) opt.bmp_every = atoi(v);
        else if (!strcmp(a, "--size")) { if (sscanf(v, "%dx%d", &opt.width, &opt.height) != 2) usage(); }
        else usage();
        i++;
    }

    const KnownVis *kv = NULL;
    for (size_t i = 0; i < sizeof g_known / sizeof g_known[0]; i++)
        if (!_stricmp(opt.vis, g_known[i].name)) kv = &g_known[i];
    if (!kv) usage();

    CreateDirectoryA(opt.out, NULL);
    CoInitialize(NULL);

    /* x87 precision matters for pixel-exact output. Windows starts threads
     * with 0x027F (53-bit precision, round to nearest, all exceptions masked),
     * which is what WMP ran with. MinGW's startup code switches to 64-bit
     * extended precision (0x037F), so put the Windows default back. */
    unsigned short cw = (unsigned short)opt.fpucw;
    __asm__ volatile ("fldcw %0" : : "m"(cw));

    const char *dll = opt.dll ? opt.dll : kv->dll;
    /* By bare name Wine would hand out its builtin wmp.dll, so use the full path. */
    char full[MAX_PATH];
    if (!strchr(dll, '\\') && !strchr(dll, '/') && GetFullPathNameA(dll, sizeof full, full, NULL)) dll = full;
    HMODULE crt = NULL;
    if (opt.crt) {
        crt = LoadLibraryA(opt.crt);
        if (!crt) { fprintf(stderr, "LoadLibrary(%s) failed: %lu\n", opt.crt, GetLastError()); return 1; }
        g_mod = LoadLibraryExA(dll, NULL, DONT_RESOLVE_DLL_REFERENCES);
        if (!g_mod) { fprintf(stderr, "LoadLibraryEx(%s) failed: %lu\n", dll, GetLastError()); return 1; }
        if (!load_with_crt(g_mod, crt)) return 1;
        patch_iat(g_mod);   /* hooks must be in place before DllMain / static ctors */
        IMAGE_NT_HEADERS *nt = (IMAGE_NT_HEADERS *)((BYTE *)g_mod + ((IMAGE_DOS_HEADER *)g_mod)->e_lfanew);
        BOOL (WINAPI *entry)(HINSTANCE, DWORD, void *) =
            (void *)((BYTE *)g_mod + nt->OptionalHeader.AddressOfEntryPoint);
        if (!entry(g_mod, DLL_PROCESS_ATTACH, NULL)) { fprintf(stderr, "DllMain failed\n"); return 1; }
    } else {
        g_mod = LoadLibraryA(dll);
        if (!g_mod) { fprintf(stderr, "LoadLibrary(%s) failed: %lu\n", dll, GetLastError()); return 1; }
        patch_iat(g_mod);
    }
    if (opt.trace_rand) g_randlog = open_out("rand.txt", "w");
    set_clock(0);

    /* Battery reads its resolution from the registry on every surface creation and
       SetResolution stores it there: start each run from the default (1, 384x288). */
    if (!_stricmp(kv->name, "battery")) {
        HKEY key;
        if (RegOpenKeyExW(HKEY_CURRENT_USER, L"Software\\Microsoft\\MediaPlayer\\Battery", 0, KEY_SET_VALUE, &key) == ERROR_SUCCESS) {
            RegDeleteValueW(key, L"Resolution");
            RegCloseKey(key);
        }
    }

    IWMPEffects2 *fx = NULL;
    HRESULT hr;
    if (kv->creator) {
        const DWORD wmp_base = 0x4b5b0000;
        if ((DWORD)(UINT_PTR)g_mod != wmp_base) { fprintf(stderr, "%s relocated to %p\n", dll, (void *)g_mod); return 1; }
        HRESULT (WINAPI *create)(IUnknown *, REFIID, void **) = (void *)(UINT_PTR)kv->creator;
        hr = create(NULL, &IID_IWMPEffects, (void **)&fx);
        if (FAILED(hr)) { fprintf(stderr, "creator 0x%08lx: 0x%08lx\n", kv->creator, hr); return 1; }
    } else {
        HRESULT (WINAPI *gco)(REFCLSID, REFIID, void **) =
            (void *)GetProcAddress(g_mod, "DllGetClassObject");
        IClassFactory *cf = NULL;
        hr = gco ? gco(&kv->clsid, &IID_IClassFactory, (void **)&cf) : E_FAIL;
        if (FAILED(hr)) { fprintf(stderr, "DllGetClassObject: 0x%08lx\n", hr); return 1; }
        hr = cf->lpVtbl->CreateInstance(cf, NULL, &IID_IWMPEffects, (void **)&fx);
        cf->lpVtbl->Release(cf);
        if (FAILED(hr)) { fprintf(stderr, "CreateInstance: 0x%08lx\n", hr); return 1; }
    }

    /* Alchemy's CToleranceRenderData (object+0xd8, i.e. interface+0x5c) caches
     * CPUID: +0x32 = MMX, +0x33 = SSE. They pick the effects' code paths (e.g.
     * CToleranceShiftData::PerformShift), so force them for reproducible,
     * host-independent captures of each path. */
    const char *cpu = opt.cpu ? opt.cpu : "sse";
    int is_alchemy = !_stricmp(kv->name, "alchemy");
    if (is_alchemy) {
        BYTE *rd = (BYTE *)fx + 0x5c;
        if (!strcmp(cpu, "sse")) { rd[0x32] = 1; rd[0x33] = 1; }
        else if (!strcmp(cpu, "mmx")) { rd[0x32] = 1; rd[0x33] = 0; }
        else if (!strcmp(cpu, "nommx")) { rd[0x32] = 0; rd[0x33] = 0; }
        else if (strcmp(cpu, "host")) { fprintf(stderr, "bad --cpu %s\n", cpu); return 2; }
    }
    /* CToleranceEffects (object+0x3d8 = interface+0x35c): TArray<effect*> with
     * data at +8 and count at +0xc. The effect's type is at +0x44. */
    unsigned keep_mask = ~0u;
    if (is_alchemy && opt.effects) {
        BYTE *effects = (BYTE *)fx + 0x35c;
        BYTE **list = *(BYTE ***)(effects + 8);
        int count = *(int *)(effects + 0xc);
        keep_mask = 0;
        for (const char *p = opt.effects; *p; ) {
            keep_mask |= 1u << strtoul(p, (char **)&p, 10);
            if (*p == ',') p++;
            else if (*p) { fprintf(stderr, "bad --effects %s\n", opt.effects); return 2; }
        }
        if (count <= 0) { fprintf(stderr, "--effects: no effects registered yet\n"); return 1; }
        for (int i = 0; i < count; i++)
            if (!(keep_mask & (1u << i))) *(int *)(list[i] + 0x44) = 0x7fff;
    }

    FILE *meta = open_out("meta.txt", "w");
    fprintf(meta, "vis=%s\ndll=%s\nbase=%p\nframes=%d\nwidth=%d\nheight=%d\nfps=%g\nseed=%u\npreset=%d\nlevels=%s\n",
            kv->name, dll, (void *)g_mod, opt.frames, opt.width, opt.height, opt.fps, opt.seed,
            opt.preset, opt.levels ? opt.levels : "synthetic");
    if (is_alchemy) {
        BYTE *rd = (BYTE *)fx + 0x5c;
        fprintf(meta, "cpu=%s\ncpu_mmx=%d\ncpu_sse=%d\n", cpu, rd[0x32], rd[0x33]);
        if (opt.effects) fprintf(meta, "effects_keep_mask=0x%x\n", keep_mask);
        if (opt.paint > 0) fprintf(meta, "paint=%d\n", opt.paint);
    }
    for (size_t i = 0; i < NHOOKS; i++)
        fprintf(meta, "hook %s!%s patched=%d\n", g_hooks[i].dll, g_hooks[i].name, g_hooks[i].patched);
    /* Which C runtime did the DLL bind to? Wine's builtin DLLs carry a
     * "Wine builtin DLL" marker right after the DOS header. */
    if (!crt) crt = GetModuleHandleA("msvcrt.dll");
    if (crt) {
        char path[MAX_PATH] = "";
        GetModuleFileNameA(crt, path, sizeof path);
        int builtin = !memcmp((char *)crt + 0x40, "Wine builtin DLL", 16);
        fprintf(meta, "msvcrt=%s (%s)\n", path, builtin ? "wine builtin" : "native");
    }
    BSTR s = NULL;
    if (SUCCEEDED(fx->lpVtbl->GetTitle(fx, &s))) { print_bstr(meta, "title=", s); SysFreeString(s); }
    DWORD caps = 0;
    fx->lpVtbl->GetCapabilities(fx, &caps);
    fprintf(meta, "capabilities=0x%lx\n", caps);
    unsigned short fpucw;
    __asm__ volatile ("fnstcw %0" : "=m"(fpucw));
    fprintf(meta, "x87_control_word=0x%04x\n", fpucw);
    {
        /* Battery turns Randomization's transitions on only with enough memory. */
        MEMORYSTATUS ms = {sizeof ms};
        GlobalMemoryStatus(&ms);
        fprintf(meta, "mem_total_phys=%lu\nmem_avail_phys=%lu\n", (unsigned long)ms.dwTotalPhys,
                (unsigned long)ms.dwAvailPhys);
    }
    LONG npresets = 0;
    fx->lpVtbl->GetPresetCount(fx, &npresets);
    fprintf(meta, "preset_count=%ld\n", npresets);
    for (LONG p = 0; p < npresets; p++) {
        char label[32];
        snprintf(label, sizeof label, "preset[%ld]=", p);
        s = NULL;
        if (SUCCEEDED(fx->lpVtbl->GetPresetTitle(fx, p, &s))) { print_bstr(meta, label, s); SysFreeString(s); }
    }

    /* What WMP does on media change. */
    BSTR title = SysAllocString(L"wmp-viz harness");
    fx->lpVtbl->MediaInfo(fx, opt.channels, 44100, title);
    fprintf(meta, "channels=%d\n", opt.channels);
    if (opt.repeat_every > 0) fprintf(meta, "repeat_every=%d\n", opt.repeat_every);
    if (opt.states) fprintf(meta, "states=%s\n", opt.states);
    if (opt.switches) fprintf(meta, "switch=%s\n", opt.switches);
    if (opt.resolutions) fprintf(meta, "resolution=%s\n", opt.resolutions);
    SysFreeString(title);
    if (opt.preset >= 0) {
        hr = fx->lpVtbl->SetCurrentPreset(fx, opt.preset);
        fprintf(meta, "SetCurrentPreset=0x%08lx\n", hr);
    }
    for (const char *p = opt.setters; p && *p; ) {
        char *end;
        unsigned long off = strtoul(p, &end, 0), val = *end == '=' ? strtoul(end + 1, &end, 0) : 0;
        if (!kv->fx_off || off < 0x1c || off % 4) { fprintf(stderr, "bad --set %s\n", opt.setters); return 2; }
        void **obj = (void **)((BYTE *)fx - kv->fx_off);
        HRESULT (WINAPI *set)(void *, unsigned long) = ((void ***)obj)[0][off / 4];
        hr = set(obj, val);
        fprintf(meta, "set[0x%lx]=0x%lx -> 0x%08lx\n", off, val, hr);
        p = *end == ',' ? end + 1 : end;
    }
    fclose(meta);

    /* Render target: top-down 32-bit DIB section. */
    BITMAPINFO bi = {{sizeof(BITMAPINFOHEADER), opt.width, -opt.height, 1, 32, BI_RGB}};
    void *bits = NULL;
    HDC screen = GetDC(NULL);
    HDC mem = CreateCompatibleDC(screen);
    ReleaseDC(NULL, screen);
    HBITMAP dib = CreateDIBSection(mem, &bi, DIB_RGB_COLORS, &bits, NULL, 0);
    if (!dib) { fprintf(stderr, "CreateDIBSection failed\n"); return 1; }
    SelectObject(mem, dib);
    size_t frame_bytes = (size_t)opt.width * opt.height * 4;
    memset(bits, 0, frame_bytes);
    RECT rc = {0, 0, opt.width, opt.height};

    FILE *lin = NULL;
    if (opt.levels && !(lin = fopen(opt.levels, "rb"))) { fprintf(stderr, "cannot open %s\n", opt.levels); return 1; }
    FILE *fframes = open_out(opt.hash_frames ? "frames.hash" : "frames.raw", "wb");
    FILE *flevels = open_out("levels.raw", "wb");
    FILE *ftrace = open_out("trace.txt", "w");
    FILE *fzoom = is_alchemy ? open_out("zoom.raw", "wb") : NULL;
    FILE *fpeek = opt.peek ? open_out("peek.raw", "wb") : NULL;
    fprintf(ftrace, "# frame vt_ms hresult rand_calls%s\n", opt.alchemy_check ? " surface_diff" : "");

    static TimedLevel tl;
    for (int f = 0; f < opt.frames; f++) {
        set_clock(f);
        if (lin) {
            if (fread(&tl, 4096, 1, lin) != 1) { fprintf(stderr, "levels file ended at frame %d\n", f); break; }
        } else {
            synth_levels(f, &tl);
        }
        tl.state = play_state;
        for (const char *p = opt.states; p && *p; ) {
            int from, st, n = 0;
            if (sscanf(p, "%d:%d%n", &from, &st, &n) != 2) { fprintf(stderr, "bad --states %s\n", opt.states); return 2; }
            if (f >= from) tl.state = st;
            p += n;
            if (*p == ',') p++;
        }
        {
            int tf = opt.repeat_every > 0 && f > 0 && f % opt.repeat_every == 0 ? f - 1 : f;
            tl.timeStamp = (LONGLONG)((double)tf * 10000000.0 / opt.fps);
        }
        fwrite(&tl, 4096, 1, flevels);

        unsigned long r0 = g_rand_calls;
        unsigned short cw_before;
        __asm__ volatile ("fnstcw %0" : "=m"(cw_before));
        if (cw_before != (unsigned short)opt.fpucw)
            fprintf(stderr, "frame %d: x87 control word changed to 0x%04x\n", f, cw_before);
        if (is_alchemy && opt.paint > 0 && f >= 1 && (f - 1) % opt.paint == 0)
            alchemy_paint((IWMPEffects2 *)fx, (unsigned)((f - 1) / opt.paint));
        for (const char *p = opt.switches; p && *p; ) {
            int from, preset, n = 0;
            if (sscanf(p, "%d:%d%n", &from, &preset, &n) != 2) { fprintf(stderr, "bad --switch %s\n", opt.switches); return 2; }
            if (f == from) {
                HRESULT shr = fx->lpVtbl->SetCurrentPreset(fx, preset);
                if (FAILED(shr)) fprintf(stderr, "frame %d: SetCurrentPreset(%d) = 0x%08lx\n", f, preset, shr);
            }
            p += n;
            if (*p == ',') p++;
        }
        for (const char *p = opt.resolutions; p && *p; ) {
            int from, res, n = 0;
            if (sscanf(p, "%d:%d%n", &from, &res, &n) != 2 || _stricmp(kv->name, "battery")) {
                fprintf(stderr, "bad --resolution %s (battery only)\n", opt.resolutions);
                return 2;
            }
            if (f == from) {
                /* Battery's resolution interface sits just before IWMPEffects (obj+0xcf4 vs +0xcf8):
                   QueryInterface, AddRef, Release, GetResolutions, GetResolution, SetResolution. */
                void **itf = (void **)((BYTE *)fx - 4);
                HRESULT (WINAPI *set_res)(void *, LONG) = ((void ***)itf)[0][5];
                HRESULT rhr = set_res(itf, res);
                if (FAILED(rhr)) fprintf(stderr, "frame %d: SetResolution(%d) = 0x%08lx\n", f, res, rhr);
            }
            p += n;
            if (*p == ',') p++;
        }
        hr = fx->lpVtbl->Render(fx, &tl, mem, &rc);
        GdiFlush();

        if (opt.hash_frames) {
            unsigned long long hsh = 0xcbf29ce484222325ULL;
            for (size_t b = 0; b < (size_t)frame_bytes; b++) hsh = (hsh ^ ((BYTE *)bits)[b]) * 0x100000001b3ULL;
            fprintf(fframes, "%016llx\n", hsh);
        } else
            fwrite(bits, frame_bytes, 1, fframes);
        if (fzoom) fwrite((BYTE *)fx + 0x5c + 0x48, 16, 1, fzoom);
        for (const char *p = opt.peek; fpeek && *p; ) {
            char *end;
            unsigned long off = strtoul(p, &end, 0), len = *end == ':' ? strtoul(end + 1, &end, 0) : 0;
            if (!len) { fprintf(stderr, "bad --peek %s\n", opt.peek); return 2; }
            fwrite((BYTE *)fx + off, len, 1, fpeek);
            p = *end == ',' ? end + 1 : end;
        }
        fprintf(ftrace, "%d %lu 0x%08lx %lu", f, g_vt_ms, hr, g_rand_calls - r0);
        if (opt.alchemy_check) fprintf(ftrace, " %d", alchemy_surface_diff(fx, bits));
        fputc('\n', ftrace);
        if (opt.bmp_every > 0 && f % opt.bmp_every == 0) write_bmp(f, bits);
    }

    fclose(fframes); fclose(flevels); fclose(ftrace);
    if (fzoom) fclose(fzoom);
    if (fpeek) fclose(fpeek);
    if (lin) fclose(lin);
    if (g_randlog) fclose(g_randlog);
    fx->lpVtbl->Release(fx);
    DeleteDC(mem);
    DeleteObject(dib);
    printf("rendered %d frames to %s\n", opt.frames, opt.out);
    return 0;
}
