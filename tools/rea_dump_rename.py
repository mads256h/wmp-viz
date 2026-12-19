#!/usr/bin/env python3
"""Merge a `rea decompile-all` dump (plus per-address `rea decompile --json`
results for functions Ghidra never created) into one file per function, with
Ghidra's FUN_/DAT_/PTR_ placeholders replaced by names from a pdb2names TSV.

usage: rea_dump_rename.py DUMP_DIR SYMBOLS_TSV OUT_DIR
  DUMP_DIR/functions/*.c   from decompile-all
  DUMP_DIR/extra/*.json    optional, from `rea decompile <bin> <addr> --json`
"""
import json, pathlib, re, sys

dump, tsv, out = map(pathlib.Path, sys.argv[1:4])
names = {}
for line in tsv.read_text().splitlines():
    va, kind, gname, *_ = line.split('\t')
    a = int(va, 16)
    clean = re.sub(r'[^A-Za-z0-9_:~]', '_', gname).replace('::', '__')
    names.setdefault(a, clean)

def rename(text):
    def sub(m):
        a = int(m.group(2), 16)
        return names.get(a, m.group(0)) if m.group(1) != 'PTR_' else m.group(0)
    text = re.sub(r'\b(FUN_|DAT_|LAB_|PTR_FUN_)([0-9a-f]{8})\b', sub, text)
    return text

out.mkdir(parents=True, exist_ok=True)
funcs = {}
for f in sorted((dump / 'functions').glob('*.c')):
    body = '\n'.join(l for l in f.read_text().splitlines() if not l.startswith('// ') or l.startswith('// range'))
    funcs[int(f.stem, 16)] = body
for f in sorted((dump / 'extra').glob('*.json')) if (dump / 'extra').exists() else []:
    try:
        j = json.loads(f.read_text())
        code = j['normalized_result']['pseudocode'] if isinstance(j['normalized_result'], dict) else j['normalized_result']
    except Exception as e:
        print(f'skip {f.name}: {e}', file=sys.stderr); continue
    funcs[int(f.stem, 16)] = '// (not a Ghidra function; decompiled on the fly, extent may be wrong)\n' + code

allc = []
for a, body in sorted(funcs.items()):
    n = names.get(a, f'FUN_{a:08x}')
    text = f'// {a:#010x} {n}\n' + rename(body).replace(f'UndefinedFunction_{a:08x}', n)
    (out / f'{a:08x}_{n[:80]}.c').write_text(text)
    allc.append(text)
(out / 'ALL.c').write_text('\n\n'.join(allc))
print(f'{len(funcs)} functions -> {out}')
