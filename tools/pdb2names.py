#!/usr/bin/env python3
"""Turn a PDB's public symbols into an address -> name table.

Usage: pdb2names.py <file.pdb> <image_base hex> > names.tsv
Needs llvm-pdbutil and llvm-undname on PATH (nixpkgs#llvm).
Output columns: va, kind (func/data), ghidra_name, demangled, mangled
"""
import re, subprocess, sys

pdb, base = sys.argv[1], int(sys.argv[2], 16)

def run(*a, inp=None):
    return subprocess.run(a, input=inp, capture_output=True, text=True, check=a[0] != 'llvm-undname').stdout

# Section virtual addresses, 1-based, in the order llvm-pdbutil lists them.
secs = [int(m, 16) for m in re.findall(r'^\s*([0-9A-F]+) virtual address', run('llvm-pdbutil', 'dump', '--section-headers', pdb), re.M)]

pubs = re.findall(r"S_PUB32 \[size = \d+\] `([^`]*)`\s*\n\s*flags = ([^,]*), addr = (\d+):(\d+)", run('llvm-pdbutil', 'dump', '--publics', pdb))
mangled = [p[0] for p in pubs]
dem = run('llvm-undname', '--no-calling-convention', '--no-return-type', '--no-access-specifier', '--no-member-type', inp='\n'.join(mangled) + '\n')
# llvm-undname echoes each input line, then the result, separated by blank lines.
blocks = [b.splitlines() for b in dem.strip().split('\n\n')]
demap = {b[0]: (b[1] if len(b) > 1 and not b[1].startswith('error:') else b[0]) for b in blocks if b}

def ghidra_name(m, d):
    if not m.startswith('?'):
        return m
    if m.startswith('??_C@'):        # string literal
        return None
    n = d.split('(')[0].strip() if '(' in d and not d.startswith('`') else d
    n = re.sub(r"[^A-Za-z0-9_:~<>`',$ ]", '_', n).replace(' ', '_')
    return n or None

rows = {}
for m, flags, sec, off in pubs:
    sec, off = int(sec), int(off)
    if not (1 <= sec <= len(secs)):
        continue
    va = base + secs[sec - 1] + off
    d = demap.get(m, m)
    g = ghidra_name(m, d)
    kind = 'func' if 'function' in flags else 'data'
    rows.setdefault(va, []).append((kind, g, d, m))

for va in sorted(rows):
    for kind, g, d, m in rows[va]:
        print(f'0x{va:08x}\t{kind}\t{g or ""}\t{d}\t{m}')
