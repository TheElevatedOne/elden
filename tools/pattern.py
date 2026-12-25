#!/usr/bin/env python3
"""pattern.py RVA[=NAME]...: the shortest byte pattern from the start of an instruction that is in the game's code only once.
Offsets to other places (calls, jumps out of the function, data) become wildcards. With --min N at least N bytes."""
import os, re, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import exe
from capstone import CS_ARCH_X86, CS_MODE_64, Cs

cs = Cs(CS_ARCH_X86, CS_MODE_64); cs.detail = True
args = sys.argv[1:]; least = 12
if args and args[0] == "--min": least = int(args[1]); args = args[2:]


def pattern(rva):
    o = exe.offset(rva); out = []; places = None; function = exe.function_of(rva) or (rva, rva + 4096)
    for i in cs.disasm(exe.data[o:o + 400], rva):
        raw = [b"%02X" % b for b in i.bytes]; e = i.encoding
        relative = "[rip" in i.op_str
        if relative and e.disp_offset:
            raw[e.disp_offset:e.disp_offset + e.disp_size] = [b"??"] * e.disp_size
        elif (i.mnemonic == "call" or i.mnemonic.startswith("j")) and e.imm_size == 4:
            target = i.operands[0].imm
            if not function[0] <= target < function[1]: raw[e.imm_offset:e.imm_offset + 4] = [b"??"] * 4
        out += raw
        if len(out) < least: continue
        if places is None:
            runs, at = [], 0  # the longest run without wildcards finds the candidates
            while at < len(out):
                n = 0
                while at + n < len(out) and out[at + n] != b"??": n += 1
                runs.append((n, at)); at += n + 1
            n, start = max(runs); run = bytes(int(b, 16) for b in out[start:start + n]); places = []; f = exe.data.find(run)
            while f >= 0: places.append(f - start); f = exe.data.find(run, f + 1)
        places = [f for f in places if all(b == b"??" or exe.data[f + k] == int(b, 16) for k, b in enumerate(out))]
        code = [f for f in places if (r := exe.rva_of(f)) and any(s[5] and s[0] <= r < s[0] + s[1] for s in exe.sections)]
        if len(code) == 1:
            while out[-1] == b"??": out.pop()
            return b" ".join(out).decode(), len(out)
    return None, 0


for a in args:
    r, _, name = a.partition("="); p, n = pattern(int(r, 16))
    print("%s %s %d: %s" % (r, name, n, p))
