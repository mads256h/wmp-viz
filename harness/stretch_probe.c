/*
 * stretch_probe: which source pixel GDI's StretchBlt (COLORONCOLOR, SRCCOPY) copies to each
 * destination pixel, on the system it runs on (a real XP, to model it in the port).
 *
 *   stretch_probe SW SH DW DH [SW SH DW DH ...] > out.txt
 *
 * For each size pair, two sources: a 32-bit DIB whose pixels are x | y << 12, and an 8-bit
 * DIB (as Battery's DirectDraw surfaces are) whose palette index is x (then y) modulo 256,
 * through a palette of distinct colours. The destination is a 32-bit DIB. Prints
 *   size SW SH DW DH
 *   cols32 x0 x1 ...    source column of each destination column (row 0)
 *   rows32 y0 y1 ...    source row of each destination row (column 0)
 *   sep32 0|1           whether every pixel is (cols[x], rows[y])
 *   cols8 ... / rows8 ...  the same through the 8-bit source (values modulo 256)
 */
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>

static HBITMAP dib(HDC dc, int w, int h, int bpp, void **bits, const RGBQUAD *pal) {
    struct { BITMAPINFOHEADER h; RGBQUAD pal[256]; } bi;
    ZeroMemory(&bi, sizeof bi);
    bi.h.biSize = sizeof bi.h;
    bi.h.biWidth = w;
    bi.h.biHeight = -h; /* top-down */
    bi.h.biPlanes = 1;
    bi.h.biBitCount = (WORD)bpp;
    bi.h.biCompression = BI_RGB;
    if (pal) {
        bi.h.biClrUsed = 256;
        memcpy(bi.pal, pal, sizeof bi.pal);
    }
    return CreateDIBSection(dc, (BITMAPINFO *)&bi, DIB_RGB_COLORS, bits, NULL, 0);
}

/* Stretches src (already selected into sdc) to a dw x dh 32-bit DIB; returns its pixels. */
static DWORD *stretch(HDC sdc, int sw, int sh, int dw, int dh, HDC ddc, HBITMAP *keep) {
    void *bits;
    HBITMAP b = dib(ddc, dw, dh, 32, &bits, NULL);
    SelectObject(ddc, b);
    SetStretchBltMode(ddc, COLORONCOLOR);
    StretchBlt(ddc, 0, 0, dw, dh, sdc, 0, 0, sw, sh, SRCCOPY);
    GdiFlush();
    *keep = b;
    return bits;
}

int main(int argc, char **argv) {
    HDC screen = GetDC(NULL);
    HDC sdc = CreateCompatibleDC(screen), ddc = CreateCompatibleDC(screen);
    RGBQUAD pal[256];
    for (int i = 0; i < 256; i++) {
        /* Distinct colours, so the destination's colour gives the index back. */
        pal[i].rgbBlue = (BYTE)i;
        pal[i].rgbGreen = (BYTE)(255 - i);
        pal[i].rgbRed = (BYTE)(i * 7);
        pal[i].rgbReserved = 0;
    }
    for (int a = 1; a + 3 < argc; a += 4) {
        int sw = atoi(argv[a]), sh = atoi(argv[a + 1]), dw = atoi(argv[a + 2]), dh = atoi(argv[a + 3]);
        printf("size %d %d %d %d\n", sw, sh, dw, dh);

        void *sbits;
        HBITMAP sb = dib(screen, sw, sh, 32, &sbits, NULL);
        SelectObject(sdc, sb);
        for (int y = 0; y < sh; y++)
            for (int x = 0; x < sw; x++) ((DWORD *)sbits)[y * sw + x] = (DWORD)x | (DWORD)y << 12;
        HBITMAP db;
        DWORD *d = stretch(sdc, sw, sh, dw, dh, ddc, &db);
        printf("cols32");
        for (int x = 0; x < dw; x++) printf(" %lu", d[x] & 0xfff);
        printf("\nrows32");
        for (int y = 0; y < dh; y++) printf(" %lu", (d[y * dw] >> 12) & 0xfff);
        int sep = 1;
        for (int y = 0; y < dh && sep; y++)
            for (int x = 0; x < dw; x++)
                if ((d[y * dw + x] & 0xffffff) != ((d[x] & 0xfff) | (d[y * dw] & 0xfff000))) { sep = 0; break; }
        printf("\nsep32 %d\n", sep);
        (void)db; /* left selected and leaked: a probe */

        /* 8-bit source: columns, then rows. */
        for (int pass = 0; pass < 2; pass++) {
            BYTE *p;
            HBITMAP pb = dib(screen, sw, sh, 8, (void **)&p, pal);
            SelectObject(sdc, pb);
            int pitch = (sw + 3) & ~3;
            for (int y = 0; y < sh; y++)
                for (int x = 0; x < sw; x++) p[y * pitch + x] = (BYTE)(pass ? y : x);
            DWORD *q = stretch(sdc, sw, sh, dw, dh, ddc, &db);
            printf(pass ? "rows8" : "cols8");
            int n = pass ? dh : dw;
            for (int i = 0; i < n; i++) printf(" %lu", (unsigned long)(pass ? q[i * dw] : q[i]) & 0xff);
            printf("\n");
            SelectObject(sdc, sb);
            DeleteObject(pb);
            (void)db;
        }
        DeleteObject(sb);
    }
    return 0;
}
