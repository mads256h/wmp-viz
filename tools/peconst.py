#!/usr/bin/env python3
"""Read typed constants from a PE image by virtual address.

usage: peconst.py DLL VA[:TYPE[xCOUNT]] ...
TYPE: f (float), d (double), i (int32), I (uint32), h (int16), b (uint8), s (utf-16 string)
e.g. peconst.py wmp/mpvis.dll 0x4b0d2414:f 0x4b0d2140:d 0x4b0d3000:ix8
"""
import struct, sys

data = open(sys.argv[1], 'rb').read()
pe = struct.unpack_from('<I', data, 0x3c)[0]
nsec = struct.unpack_from('<H', data, pe + 6)[0]
optsz = struct.unpack_from('<H', data, pe + 20)[0]
base = struct.unpack_from('<I', data, pe + 24 + 28)[0]
secs = [struct.unpack_from('<8sIIII', data, pe + 24 + optsz + i * 40) for i in range(nsec)]

def off(va):
    rva = va - base
    for _, vsize, vaddr, rsize, raw in secs:
        if vaddr <= rva < vaddr + max(vsize, rsize):
            return raw + rva - vaddr
    raise ValueError(f'{va:#x} not in any section')

for arg in sys.argv[2:]:
    va, _, spec = arg.partition(':')
    va = int(va, 0)
    spec = spec or 'd'
    ty, _, cnt = spec.partition('x')
    cnt = int(cnt or 1)
    o = off(va)
    if ty == 's':
        end = data.index(b'\0\0', o)
        while (end - o) % 2: end = data.index(b'\0\0', end + 1)
        print(f'{va:#x} s {data[o:end].decode("utf-16le")!r}')
        continue
    size = struct.calcsize('<' + ty)
    vals = [struct.unpack_from('<' + ty, data, o + i * size)[0] for i in range(cnt)]
    print(f'{va:#x} {ty} ' + ' '.join(repr(v) for v in vals))
