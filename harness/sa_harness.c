/*
 * Reference harness for WMP9's audio analysis: push PCM through wmp.dll's own
 * "WMPlayer Spectrum Analyzer DMO" and dump every frame it produces.
 *
 *   sa_harness.exe --dll wmp.dll --in PCMFILE --out DIR --rate HZ --channels N --bits B [--chunk BYTES[,BYTES...]]
 *
 * --chunk sets the input buffer size; a list is cycled through (buffer sizes affect framing).
 *
 * PCMFILE is raw interleaved little-endian PCM. DIR gets:
 *   meta.txt  rate, channels, bits, chunk size, frame count
 *   sa.raw    one record per analysis frame, in order:
 *               int64 timestamp (100 ns), u8 spectrumA[2][1024], u8 waveform[2][1024],
 *               u8 spectrumB[2][1024]
 *             Channel 1 is zero for mono input.
 *
 * With --events FILE the harness instead plays a script against a fake playback clock
 * and records what GetTimedLevel returns (gtl.raw). One event per line:
 *   P          ProcessInput + ProcessOutput of the next buffer
 *   C t s      the clock now reads time t (100 ns) and state s (installs the clock)
 *   N          remove the clock
 *   L ms       IWMPSpectrumAnalyzer::SetLatency(ms)
 *   G f        GetTimedLevel(f) into a buffer pre-filled with 0xCD; record:
 *              int32 hr, int32 state, int64 timestamp, u8 frequency[2][1024], u8 waveform[2][1024]
 *
 * See docs/re/wmp-spectrum.md for the object layout used here.
 */
#define COBJMACROS
#include <windows.h>
#include <mediaobj.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>

#define WMP_BASE 0x4b5b0000u
#define RVA(va) ((va) - WMP_BASE)
#define CREATE_SA 0x4b647e9bu /* internal creator of the Spectrum Analyzer DMO */

/* Object offsets (docs/re/wmp-spectrum.md). */
#define SA_HEAD 0x58
#define SA_TAIL 0x5c
#define SA_FREE 0x60
#define FR_TIME 0x1010
#define FR_SPECB 0x1018
#define FR_LINK 0x1818

static const GUID IID_IMO_ = {0xd8ad0f58, 0x5494, 0x4102, {0x97, 0xc5, 0xec, 0x79, 0x8e, 0x59, 0xbc, 0xf4}};
static const GUID IID_IMB_ = {0x59eff8b9, 0x938c, 0x4a26, {0x82, 0xf2, 0x95, 0xcb, 0x84, 0xcd, 0xc8, 0x37}};
static const GUID IID_IUnknown_ = {0, 0, 0, {0xc0, 0, 0, 0, 0, 0, 0, 0x46}};
static const GUID MT_Audio = {0x73647561, 0x0000, 0x0010, {0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71}};
static const GUID MST_PCM = {0x00000001, 0x0000, 0x0010, {0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71}};
static const GUID FMT_WaveFormatEx = {0x05589f81, 0xc356, 0x11ce, {0xbf, 0x01, 0x00, 0xaa, 0x00, 0x55, 0x59, 0x5a}};

/* ---- a minimal IMediaBuffer over caller memory ---- */
typedef struct {
    IMediaBufferVtbl *vtbl;
    LONG ref;
    BYTE *data;
    DWORD len, max;
} Buf;

static HRESULT STDMETHODCALLTYPE buf_qi(IMediaBuffer *t, REFIID iid, void **out) {
    if (IsEqualGUID(iid, &IID_IUnknown_) || IsEqualGUID(iid, &IID_IMB_)) {
        *out = t;
        t->lpVtbl->AddRef(t);
        return S_OK;
    }
    *out = NULL;
    return E_NOINTERFACE;
}
static ULONG STDMETHODCALLTYPE buf_addref(IMediaBuffer *t) { return ++((Buf *)t)->ref; }
static ULONG STDMETHODCALLTYPE buf_release(IMediaBuffer *t) { return --((Buf *)t)->ref; } /* static lifetime */
static HRESULT STDMETHODCALLTYPE buf_setlen(IMediaBuffer *t, DWORD n) {
    Buf *b = (Buf *)t;
    if (n > b->max) return E_INVALIDARG;
    b->len = n;
    return S_OK;
}
static HRESULT STDMETHODCALLTYPE buf_getmax(IMediaBuffer *t, DWORD *n) {
    *n = ((Buf *)t)->max;
    return S_OK;
}
static HRESULT STDMETHODCALLTYPE buf_get(IMediaBuffer *t, BYTE **p, DWORD *n) {
    Buf *b = (Buf *)t;
    if (p) *p = b->data;
    if (n) *n = b->len;
    return S_OK;
}
static IMediaBufferVtbl buf_vtbl = {buf_qi, buf_addref, buf_release, buf_setlen, buf_getmax, buf_get};

/* ---- a fake playback clock: the DMO calls +0xc GetTime and +0x10 GetState ---- */
typedef struct {
    void **vtbl;
    LONGLONG time;
    LONG state;
} Clock;
static HRESULT STDMETHODCALLTYPE clk_qi(Clock *t, REFIID iid, void **out) { *out = NULL; return E_NOINTERFACE; }
static ULONG STDMETHODCALLTYPE clk_ref(Clock *t) { return 1; }
static HRESULT STDMETHODCALLTYPE clk_time(Clock *t, LONGLONG *out) { *out = t->time; return S_OK; }
static HRESULT STDMETHODCALLTYPE clk_state(Clock *t, LONG *out) { *out = t->state; return S_OK; }
static void *clk_vtbl[] = {clk_qi, clk_ref, clk_ref, clk_time, clk_state};

static void die(const char *what, HRESULT hr) {
    fprintf(stderr, "sa_harness: %s failed: 0x%08lx\n", what, (unsigned long)hr);
    exit(1);
}

int main(int argc, char **argv) {
    const char *dll = "wmp.dll", *in = NULL, *out = NULL, *events = NULL;
    unsigned rate = 44100, channels = 2, bits = 16;
    unsigned chunks[64], nchunks = 0;
    const char *chunkspec = NULL;
    for (int i = 1; i < argc; i++) {
        const char *a = argv[i], *v = i + 1 < argc ? argv[i + 1] : NULL;
        if (!v) { fprintf(stderr, "sa_harness: %s needs a value\n", a); return 2; }
        if (!strcmp(a, "--dll")) dll = v;
        else if (!strcmp(a, "--in")) in = v;
        else if (!strcmp(a, "--out")) out = v;
        else if (!strcmp(a, "--rate")) rate = strtoul(v, NULL, 0);
        else if (!strcmp(a, "--channels")) channels = strtoul(v, NULL, 0);
        else if (!strcmp(a, "--bits")) bits = strtoul(v, NULL, 0);
        else if (!strcmp(a, "--chunk")) chunkspec = v;
        else if (!strcmp(a, "--events")) events = v;
        else { fprintf(stderr, "sa_harness: unknown option %s\n", a); return 2; }
        i++;
    }
    if (!in || !out) {
        fprintf(stderr, "usage: sa_harness --in PCM --out DIR [--dll wmp.dll] [--rate 44100] [--channels 2] "
                        "[--bits 16] [--chunk BYTES]\n");
        return 2;
    }
    unsigned align = channels * (bits / 8);
    if (chunkspec) {
        for (const char *c = chunkspec; *c && nchunks < 64;) {
            char *e;
            unsigned n = strtoul(c, &e, 0);
            n -= n % align;
            if (!n || e == c) { fprintf(stderr, "sa_harness: bad --chunk %s\n", chunkspec); return 2; }
            chunks[nchunks++] = n;
            c = *e == ',' ? e + 1 : e;
        }
    } else {
        chunks[nchunks++] = align * (rate / 10); /* 100 ms, like a typical DirectShow buffer */
    }
    unsigned maxchunk = 0;
    for (unsigned i = 0; i < nchunks; i++) if (chunks[i] > maxchunk) maxchunk = chunks[i];

    FILE *f = fopen(in, "rb");
    if (!f) { perror(in); return 1; }
    fseek(f, 0, SEEK_END);
    long size = ftell(f);
    fseek(f, 0, SEEK_SET);
    BYTE *pcm = malloc(size + 1);
    if (fread(pcm, 1, size, f) != (size_t)size) { perror(in); return 1; }
    fclose(f);
    size -= size % align;

    /* x87 at the Windows default (53-bit precision), as in the visualization harness. */
    unsigned short cw = 0x027F;
    __asm__ volatile("fldcw %0" : : "m"(cw));

    CoInitialize(NULL);
    HMODULE h = LoadLibraryA(dll);
    if (!h) { fprintf(stderr, "sa_harness: LoadLibrary(%s) failed: %lu\n", dll, GetLastError()); return 1; }
    if ((uintptr_t)h != WMP_BASE) { fprintf(stderr, "sa_harness: wmp.dll relocated to %p\n", (void *)h); return 1; }

    typedef HRESULT(WINAPI * CREATE)(IUnknown *, REFIID, void **);
    IMediaObject *mo = NULL;
    HRESULT hr = ((CREATE)((BYTE *)h + RVA(CREATE_SA)))(NULL, &IID_IMO_, (void **)&mo);
    if (FAILED(hr)) die("create", hr);
    BYTE *obj = (BYTE *)mo; /* IMediaObject is at offset 0 */

    WAVEFORMATEX wf = {WAVE_FORMAT_PCM, (WORD)channels, rate, rate * align, (WORD)align, (WORD)bits, 0};
    DMO_MEDIA_TYPE mt = {0};
    mt.majortype = MT_Audio;
    mt.subtype = MST_PCM;
    mt.bFixedSizeSamples = TRUE;
    mt.lSampleSize = align;
    mt.formattype = FMT_WaveFormatEx;
    mt.cbFormat = sizeof wf;
    mt.pbFormat = (BYTE *)&wf;
    if (FAILED(hr = IMediaObject_SetInputType(mo, 0, &mt, 0))) die("SetInputType", hr);
    if (FAILED(hr = IMediaObject_SetOutputType(mo, 0, &mt, 0))) die("SetOutputType", hr);
    if (FAILED(hr = IMediaObject_AllocateStreamingResources(mo))) die("AllocateStreamingResources", hr);

    if (getenv("SA_DEBUG"))
        fprintf(stderr, "initial latency %lld (100 ns), bypass %d\n", *(long long *)(obj + 0x38), obj[0x2c]);
    /* Latency 0: with no clock, ProcessOutput drops head frames stamped before the latency. */
    typedef HRESULT(STDMETHODCALLTYPE * SETLAT)(void *, LONG);
    void **sa = (void **)(obj + 0x20);
    if (FAILED(hr = ((SETLAT)(*(void ***)sa)[4])(sa, 0))) die("set latency", hr);

    /* Method 6 (vtable 9) counts visualization users; its first call clears the bypass byte (+0x2c),
       which otherwise makes ProcessOutput a plain copy. */
    typedef HRESULT(STDMETHODCALLTYPE * ENABLE)(void *);
    if (FAILED(hr = ((ENABLE)(*(void ***)sa)[9])(sa))) die("enable analysis", hr);
    if (obj[0x2c]) { fprintf(stderr, "sa_harness: analysis still bypassed\n"); return 1; }

    char path[MAX_PATH];
    snprintf(path, sizeof path, "%s\\sa.raw", out);
    FILE *raw = fopen(path, "wb");
    if (!raw) { perror(path); return 1; }

    static Buf inb = {&buf_vtbl, 1}, outb = {&buf_vtbl, 1};
    outb.max = maxchunk;
    outb.data = malloc(maxchunk);
    static BYTE rec[0x1800];
    long frames = 0;
    unsigned ci = 0;
    FILE *ev = NULL, *gtl = NULL;
    static Clock clock = {clk_vtbl, 0, 0};
    long gets = 0;
    if (events) {
        ev = fopen(events, "r");
        if (!ev) { perror(events); return 1; }
        snprintf(path, sizeof path, "%s\\gtl.raw", out);
        gtl = fopen(path, "wb");
        if (!gtl) { perror(path); return 1; }
    }
    for (long pos = 0, chunk; pos < size || ev; pos += chunk) {
        chunk = 0;
        if (ev) {
            char line[128];
            if (!fgets(line, sizeof line, ev)) break;
            long long a1 = 0, a2 = 0;
            char op = line[0];
            sscanf(line + 1, "%lld %lld", &a1, &a2);
            if (op == 'C') {
                clock.time = a1;
                clock.state = (LONG)a2;
                *(void **)(obj + 0x1138) = &clock;
                continue;
            } else if (op == 'N') {
                *(void **)(obj + 0x1138) = NULL;
                continue;
            } else if (op == 'L') {
                typedef HRESULT(STDMETHODCALLTYPE * SETLAT2)(void *, LONG);
                ((SETLAT2)(*(void ***)sa)[4])(sa, (LONG)a1);
                continue;
            } else if (op == 'G') {
                typedef HRESULT(STDMETHODCALLTYPE * GTL)(void *, LONG, BYTE *);
                static BYTE tl[0x1010];
                memset(tl, 0xCD, sizeof tl);
                HRESULT r = ((GTL)(*(void ***)sa)[3])(sa, (LONG)a1, tl);
                fwrite(&r, 4, 1, gtl);
                fwrite(tl + 0x1000, 4, 1, gtl);  /* state */
                fwrite(tl + 0x1008, 8, 1, gtl);  /* timestamp */
                fwrite(tl, 0x1000, 1, gtl);      /* frequency, waveform */
                gets++;
                continue;
            } else if (op != 'P' || pos >= size) {
                continue;
            }
        }
        chunk = chunks[ci++ % nchunks];
        DWORD n = (DWORD)(size - pos < chunk ? size - pos : chunk);
        inb.data = pcm + pos;
        inb.len = inb.max = n;
        REFERENCE_TIME t = (REFERENCE_TIME)(pos / align) * 10000000 / rate;
        REFERENCE_TIME d = (REFERENCE_TIME)(n / align) * 10000000 / rate;
        hr = IMediaObject_ProcessInput(mo, 0, (IMediaBuffer *)&inb,
                                       DMO_INPUT_DATA_BUFFERF_TIME | DMO_INPUT_DATA_BUFFERF_TIMELENGTH, t, d);
        if (FAILED(hr)) die("ProcessInput", hr);
        for (;;) {
            DMO_OUTPUT_DATA_BUFFER ob = {(IMediaBuffer *)&outb, 0, 0, 0};
            DWORD status = 0;
            outb.len = 0;
            hr = IMediaObject_ProcessOutput(mo, 0, 1, &ob, &status);
            if (FAILED(hr)) die("ProcessOutput", hr);
            if (!(ob.dwStatus & DMO_OUTPUT_DATA_BUFFERF_INCOMPLETE)) break;
        }
        if (getenv("SA_DEBUG"))
            fprintf(stderr, "pos %ld: hr %08lx out %lu +2c %d +a8 %d +10c0 %d head %p free %p fmt %p\n", pos,
                    (unsigned long)hr, outb.len, obj[0x2c], *(int *)(obj + 0xa8), obj[0x10c0],
                    *(void **)(obj + SA_HEAD), *(void **)(obj + SA_FREE), *(void **)(obj + 0x1134));
        if (ev) continue; /* frames stay queued for GetTimedLevel */
        /* Dump the finished frames, then recycle them as GetTimedLevel would (keeping none). */
        BYTE *fr = *(BYTE **)(obj + SA_HEAD);
        while (fr) {
            BYTE *next = *(BYTE **)(fr + FR_LINK);
            fwrite(fr + FR_TIME, 8, 1, raw);
            memcpy(rec, fr, 0x1000);                      /* spectrum A, waveform */
            memcpy(rec + 0x1000, fr + FR_SPECB, 0x800);   /* spectrum B */
            if (channels < 2) {
                memset(rec + 0x400, 0, 0x400);
                memset(rec + 0xc00, 0, 0x400);
                memset(rec + 0x1400, 0, 0x400);
            }
            fwrite(rec, sizeof rec, 1, raw);
            frames++;
            *(BYTE **)(fr + FR_LINK) = *(BYTE **)(obj + SA_FREE);
            *(BYTE **)(obj + SA_FREE) = fr;
            fr = next;
        }
        *(BYTE **)(obj + SA_HEAD) = NULL;
        *(BYTE **)(obj + SA_TAIL) = NULL;
    }
    fclose(raw);
    if (gtl) fclose(gtl);

    snprintf(path, sizeof path, "%s\\meta.txt", out);
    FILE *meta = fopen(path, "w");
    fprintf(meta, "rate=%u\nchannels=%u\nbits=%u\nchunk=", rate, channels, bits);
    for (unsigned i = 0; i < nchunks; i++) fprintf(meta, i ? ",%u" : "%u", chunks[i]);
    fprintf(meta, "\nframes=%ld\nrecord=%u\n", frames, 8 + (unsigned)sizeof rec);
    if (ev) fprintf(meta, "events=1\ngets=%ld\n", gets);
    fclose(meta);
    printf("sa_harness: %ld frames\n", frames);
    return 0;
}
