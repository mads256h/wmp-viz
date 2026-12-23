/* Prints the 64-bit FNV-1a hash of each frame of a frames.raw, in hex, a line each:
 * the same hashes as `harness.exe --hash-frames`. Built for the host by harness/xp_check.py.
 *   fnvframes FILE FRAME_BYTES N */
#include <stdio.h>
#include <stdlib.h>

int main(int argc, char **argv) {
    if (argc != 4) return 2;
    FILE *f = fopen(argv[1], "rb");
    if (!f) return 1;
    size_t n = strtoull(argv[2], NULL, 10);
    long frames = atol(argv[3]);
    unsigned char *buf = malloc(n);
    for (long i = 0; i < frames && fread(buf, 1, n, f) == n; i++) {
        unsigned long long h = 0xcbf29ce484222325ULL;
        for (size_t b = 0; b < n; b++) h = (h ^ buf[b]) * 0x100000001b3ULL;
        printf("%016llx\n", h);
    }
    return 0;
}
