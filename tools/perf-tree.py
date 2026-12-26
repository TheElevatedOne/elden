#!/usr/bin/env python3
"""perf-tree.py NAME [--thread NAME] [--min PCT] [--depth N] [--under TEXT] [--top N] [--callers TEXT]

Call trees for a profile of the hidden game (tools/run.sh perf SECONDS NAME). perf itself can't unwind Windows code, so
this reads perf.data directly and unwinds every sample with the unwind tables (.pdata) of eldenring.exe and the DLLs.
Reads .rig/perf/perf-NAME.data and perf-NAME.maps.

Prints per thread (or the threads whose name or number starts with NAME): functions by inclusive and by own time, then the
tree down to PCT percent of the thread. --under starts the tree at the functions whose name contains TEXT. Functions of the
game are "E sub_RVA"; tools/names.txt can name them (one "RVA name" per line)."""
import argparse, bisect, collections, glob, mmap, os, re, struct, sys

ap = argparse.ArgumentParser()
ap.add_argument("name"); ap.add_argument("--thread"); ap.add_argument("--min", type=float, default=1.0)
ap.add_argument("--depth", type=int, default=14); ap.add_argument("--under"); ap.add_argument("--top", type=int, default=25)
ap.add_argument("--only", help="lists show only names that start with this, e.g. 'G ' for the game's own code")
ap.add_argument("--callers", help="who calls functions whose name contains this")
ap.add_argument("--folded", metavar="FILE", help="writes the stacks of --thread into a file, one per line: how often, then the functions from the outside in")
ap.add_argument("--rel", action="store_true", help="with --under: percent of that part instead of the whole thread")
ap.add_argument("--runs", help="TEXT:MS, only the samples of times when a thread was in a function whose name contains TEXT for longer than MS without a break")
ap.add_argument("--stages", metavar="TEXT", help="with --runs any:0: how long each thing that is called by the function TEXT took at most and in the middle")
ap.add_argument("--gaps", action="store_true", help="with --runs: where the thread was in long breaks between samples")
args = ap.parse_args()
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, ".rig/perf")
u16 = lambda d, o: d[o] | d[o + 1] << 8
u32 = lambda d, o: struct.unpack_from("<I", d, o)[0]
u64 = lambda d, o: struct.unpack_from("<Q", d, o)[0]


class Module:
    def __init__(self, name, base, size, path, symfile=None):
        self.name, self.base, self.size = name, base, size
        self.tag = "E" if name.lower() == "eldenring.exe" else re.sub(r"\.(dll|exe|so[.\d]*)$", "", name)
        self.begins, self.d = [], None
        self.addrs, self.names = [], []
        if symfile:
            for line in open(symfile):
                a, _, n = line.rstrip("\n").partition(" ")
                if a: self.addrs.append(int(a, 16)); self.names.append(n)
        if path and re.search(r"\.(dll|exe|drv|acm)$", path, re.I):
            f = open(path, "rb"); self.d = d = mmap.mmap(f.fileno(), 0, prot=mmap.PROT_READ)
            pe = u32(d, 0x3c); n = u16(d, pe + 6); opt = pe + 24; sec = opt + u16(d, pe + 20)
            self.sections = [struct.unpack_from("<IIII", d, sec + 40 * i + 8) for i in range(n)]
            rva, size = struct.unpack_from("<II", d, opt + 112 + 8 * 3)
            o = self.off(rva)
            self.funcs = [struct.unpack_from("<III", d, o + i) for i in range(0, size - 11, 12)] if size else []
            self.funcs = sorted(f for f in self.funcs if f[0])
            self.begins = [f[0] for f in self.funcs]
            # Exported functions have names.
            if not symfile and re.search(r"\.(dll|drv|acm)$", path, re.I):
                rva, size = struct.unpack_from("<II", d, opt + 112)
                o = self.off(rva) if size else None
                if o is not None:
                    n, names, ords = u32(d, o + 24), self.off(u32(d, o + 32)), self.off(u32(d, o + 36)); fs = self.off(u32(d, o + 28))
                    if None not in (names, ords, fs):
                        e = {}
                        for i in range(n):
                            q = self.off(u32(d, names + 4 * i))
                            if q is not None: e.setdefault(u32(d, fs + 4 * u16(d, ords + 2 * i)), d[q:d.find(b"\0", q)].decode("latin1"))
                        self.addrs = sorted(e); self.names = [e[a] for a in self.addrs]
        self.cache = {}
        if path and self.d is None and re.search(r"\.so[.\d]*$", path):
            import subprocess
            t = sorted({(int(l[0], 16), l[-1].split("@")[0]) for q in (["nm", "-D", path], ["nm", path]) for l in map(str.split, subprocess.run(q, capture_output=True, text=True).stdout.splitlines()) if len(l) == 3 and l[1] in "tTwWiuV"})
            self.addrs, self.names = [a for a, _ in t], [n for _, n in t]

    def off(self, rva):
        for vs, va, rs, rp in self.sections:
            if va <= rva < va + min(max(vs, rs), rs): return rp + rva - va
        return None

    def func(self, rva):
        i = bisect.bisect_right(self.begins, rva) - 1
        if i >= 0 and rva < self.funcs[i][1]: return self.funcs[i]
        return None

    def info(self, ui):
        r = self.cache.get(ui)
        if r: return r
        d, o = self.d, self.off(ui & ~1)
        if o is None: r = self.cache[ui] = ([], 0, 0, None); return r
        if ui & 1:                                              # the entry of another function counts
            r = self.cache[ui] = ([], 0, 0, struct.unpack_from("<III", d, o)); return r
        flags, prolog, count, frame = d[o] >> 3, d[o + 1], d[o + 2], d[o + 3]
        codes, i = [], 0
        while i < count:
            at, op = d[o + 4 + 2 * i], d[o + 5 + 2 * i]
            info, op = op >> 4, op & 15
            nxt = o + 6 + 2 * i
            if op == 0: codes.append((at, 0, info, 0)); i += 1
            elif op == 1:
                if info == 0: codes.append((at, 1, 0, u16(d, nxt) * 8)); i += 2
                else: codes.append((at, 1, 0, u32(d, nxt))); i += 3
            elif op == 2: codes.append((at, 1, 0, info * 8 + 8)); i += 1
            elif op == 3: codes.append((at, 3, 0, 0)); i += 1
            elif op == 4: codes.append((at, 4, info, u16(d, nxt) * 8)); i += 2
            elif op == 5: codes.append((at, 4, info, u32(d, nxt))); i += 3
            elif op in (8, 7): i += 2
            elif op == 9: i += 3
            else: i += 1
        chain = None
        if flags & 4:
            c = o + 4 + 2 * ((count + 1) & ~1)
            chain = struct.unpack_from("<III", d, c)
        r = self.cache[ui] = (codes, frame & 15, (frame >> 4) * 16, chain)
        return r

    def start(self, rva):
        """Start of the function rva is in (cold parts belong to their parent)."""
        f = self.func(rva)
        if not f: return None
        for _ in range(8):
            chain = self.info(f[2])[3]
            if not chain: break
            f = chain
        return f[0]

    def label(self, rva):
        s = self.start(rva) if self.d else None
        i = bisect.bisect_right(self.addrs, rva if s is None else s) - 1
        if i >= 0 and self.addrs[i] == s: return self.tag + " " + pretty(self.names[i])
        # A small function that calls nothing has no unwind data. Its start is the last aligned address behind a gap or a `ret`.
        if s is None and self.d:
            for at in range(rva & ~15, max(0, rva - 0x800), -16):
                o = self.off(at - 1)
                if o and self.d[o] in (0xCC, 0xC3, 0x90):
                    j = bisect.bisect_left(self.addrs, at)
                    named = j < len(self.addrs) and self.addrs[j] == at
                    return self.tag + " " + pretty(self.names[j]) if named else "%s leaf_%x" % (self.tag, at)
        if i >= 0 and s is None: return self.tag + " " + pretty(self.names[i])
        if s is not None: return "%s sub_%x" % (self.tag, s)
        return self.tag


def pretty(n):
    if n.startswith("??$"):
        m = re.match(r"\?\?\$(\w+)@", n)
        return (m.group(1) if m else n[:60]) + "<> " + n[3:70]
    m = re.match(r"\?+(\w+)@((?:\w+@)*)@", n)
    return "::".join(reversed([m.group(1)] + [p for p in m.group(2).split("@") if p])) if m else n


mods = {}
for line in open(os.path.join(OUT, f"perf-{args.name}.maps")):
    p = line.rstrip("\n").split(None, 5)
    if len(p) < 6 or not p[5].startswith("/") or p[5].startswith(("/dev", "/memfd", "/SYSV")): continue
    lo, hi = (int(x, 16) for x in p[0].split("-")); path = p[5].removesuffix(" (deleted)").removeprefix("/run/host")
    if not re.search(r"\.(dll|exe|drv|acm|so[.\d]*)$", path, re.I): continue
    # Wine maps the head of a DLL from the file and the rest without its name, so the size comes from the head.
    if int(p[2], 16) == 0 and path not in mods or path not in mods: mods[path] = [lo - int(p[2], 16) * path.lower().endswith("so"), hi]
    mods[path][1] = max(mods[path][1], hi)
for path, m in mods.items():
    if re.search(r"\.(dll|exe|drv|acm)$", path, re.I) and os.path.exists(path):
        h = open(path, "rb").read(4096); m[1] = m[0] + u32(h, u32(h, 0x3c) + 24 + 56)
mods = [(os.path.basename(p), lo, hi - lo, p if os.path.exists(p) else None) for p, (lo, hi) in mods.items()]
syms = {"eldenring.exe": os.path.join(ROOT, "tools/names.txt")} if os.path.exists(os.path.join(ROOT, "tools/names.txt")) else {}
modules = sorted((Module(n, b, s, p, syms.get(n)) for n, b, s, p in mods), key=lambda m: m.base)
bases = [m.base for m in modules]


def module(ip):
    i = bisect.bisect_right(bases, ip) - 1
    return modules[i] if i >= 0 and ip < modules[i].base + modules[i].size else None


# perf register order -> x64 register numbers
PERF2X64 = {0: 0, 1: 3, 2: 1, 3: 2, 4: 6, 5: 7, 6: 5, 7: 4, **{16 + i: 8 + i for i in range(8)}}


def epilog(m, rva, gpr, rd):
    """If rva is inside an epilogue, returns the caller's rip and rsp."""
    d, o = m.d, m.off(rva)
    if o is None: return None
    sp, regs = gpr[4], {}
    for _ in range(12):
        b = d[o]
        if b == 0xc3 or (b == 0xf3 and d[o + 1] == 0xc3):
            ret = rd(sp)
            if ret is None: return None
            for r, v in regs.items(): gpr[r] = v
            gpr[4] = sp + 8
            return ret
        if 0x58 <= b <= 0x5f: r, o = b - 0x58, o + 1
        elif b == 0x41 and 0x58 <= d[o + 1] <= 0x5f: r, o = d[o + 1] - 0x58 + 8, o + 2
        elif b == 0x48 and d[o + 1] == 0x83 and d[o + 2] == 0xc4: sp += d[o + 3]; o += 4; continue
        elif b == 0x48 and d[o + 1] == 0x81 and d[o + 2] == 0xc4: sp += u32(d, o + 3); o += 7; continue
        else: return None
        v = rd(sp)
        if v is None: return None
        regs[r] = v; sp += 8
    return None


def unwind(ip, gpr, stack):
    sp0, size = gpr[4], len(stack)
    def rd(a):
        a -= sp0
        return u64(stack, a) if 0 <= a <= size - 8 else None
    out = []
    first = True
    while len(out) < 120:
        m = module(ip if first else ip - 1)
        if m is None or m.d is None:
            out.append((m, ip - m.base if m else ip))
            # Wine's side of a system call runs on a stack of its own; at its end is where the game's side goes on.
            if m is not None and first:
                for a in range(0, size - 8, 8):
                    v = u64(stack, a); q = module(v)
                    if q is not None and q.d is not None and q.name.lower() in ("ntdll.dll", "win32u.dll"):
                        k = q.off(v - q.base)
                        if k and (q.d[k - 2:k] == b"\x0f\x05" or q.d[k - 7:k] == b"\xff\x14\x25\x00\x10\xfe\x7f"): out.append((q, v - q.base)); break
            break
        rva = ip - m.base
        out.append((m, rva if first else rva - 1))
        f = m.func(rva if first else rva - 1)
        if f is None:
            if not first: break
            ip = rd(gpr[4])
            if ip is None: break
            gpr[4] += 8; first = False
            continue
        if first:
            r = epilog(m, rva, gpr, rd)
            if r is not None: ip = r; first = False; continue
        off, inprolog = rva - f[0], True
        ui, bad = f[2], False
        while True:
            codes, freg, foff, chain = m.info(ui)
            fp_set = freg and (not inprolog or any(c[1] == 3 and c[0] <= off for c in codes) or not any(c[1] == 3 for c in codes))
            basesp = gpr[freg] - foff if fp_set else gpr[4]
            for at, op, reg, val in codes:
                if inprolog and at > off: continue
                if op == 0:
                    v = rd(gpr[4])
                    if v is None: bad = True; break
                    gpr[reg] = v; gpr[4] += 8
                elif op == 1: gpr[4] += val
                elif op == 3: gpr[4] = gpr[freg] - foff
                elif op == 4:
                    v = rd(basesp + val)
                    if v is not None: gpr[reg] = v
            if bad or not chain: break
            ui, inprolog = chain[2], False
        if bad: break
        ip = rd(gpr[4])
        if ip is None or ip == 0: break
        gpr[4] += 8; first = False
    return out


data = os.path.join(OUT, f"perf-{args.name}.data")
f = open(data, "rb"); d = mmap.mmap(f.fileno(), 0, prot=mmap.PROT_READ)
assert d[:8] == b"PERFILE2", "not a perf.data file"
attr_size, attrs_off, attrs_len, data_off, data_len = struct.unpack_from("<QQQQQ", d, 16)
sample_type = u64(d, attrs_off + 24); regs_user = u64(d, attrs_off + 80)
assert sample_type & (1 << 13), "recorded without user stacks (use tools/run.sh perf)"
reglist = [i for i in range(64) if regs_user >> i & 1]
comms, samples = {}, collections.defaultdict(collections.Counter)

names = {}


def name_of(m, rva):
    if m is None: return "? %x" % (rva >> 24)
    k = (m.base, m.start(rva) if m.d else m.addrs[max(0, bisect.bisect_right(m.addrs, rva) - 1)] if m.addrs else 0)
    if k[1] is None: k = (m.base, rva)
    n = names.get(k)
    if n is None: n = names[k] = m.label(rva)
    return n


timeline = collections.defaultdict(list)
pos, end, total = data_off, data_off + data_len, 0
while pos < end:
    typ, misc, size = struct.unpack_from("<IHH", d, pos)
    if size < 8: break
    if typ == 3:
        tid = u32(d, pos + 12); comms[tid] = d[pos + 16:pos + size].split(b"\0")[0].decode(errors="replace")
    elif typ == 9:
        o = pos + 8
        if sample_type & 1 << 16: o += 8
        ip = u64(d, o); o += 8
        tid = u32(d, o + 4); o += 8
        when = u64(d, o) if sample_type & 4 else 0
        for bit in (2, 3, 6, 9):                                # TIME ADDR ID STREAM_ID
            if sample_type & 1 << bit: o += 8
        if sample_type & 1 << 7: o += 8                         # CPU
        if sample_type & 1 << 8: o += 8                         # PERIOD
        if sample_type & 1 << 5: o += 8 + 8 * u64(d, o)         # CALLCHAIN
        abi = u64(d, o); o += 8
        if abi:
            vals = struct.unpack_from("<%dQ" % len(reglist), d, o); o += 8 * len(reglist)
            gpr = [0] * 16
            uip = ip
            for r, v in zip(reglist, vals):
                if r in PERF2X64: gpr[PERF2X64[r]] = v
                elif r == 8: uip = v
            n = u64(d, o); o += 8
            dyn = u64(d, o + n) if n else 0
            frames = unwind(uip, gpr, d[o:o + min(n, dyn)])
            stack = tuple(name_of(m, r) for m, r in frames[::-1])
            if args.runs: timeline[tid].append((when, stack))
            samples[tid][stack] += 1
            total += 1
    pos += size

if args.runs:
    text, _, least = args.runs.rpartition(":"); samples.clear(); total = 0; runs = []
    for tid, line in timeline.items():
        line.sort(key=lambda x: x[0]); at = [i for i, (_, s) in enumerate(line) if any(text in x for x in s)]
        i = 0
        while i < len(at):
            j = i
            while j + 1 < len(at) and at[j + 1] - at[j] <= 3 and line[at[j + 1]][0] - line[at[j]][0] < 4e7: j += 1
            if line[at[j]][0] - line[at[i]][0] >= float(least) * 1e6:
                runs.append((line[at[j]][0] - line[at[i]][0]) / 1e6)
                for _, s in line[at[i]:at[j] + 1]: samples[tid][s] += 1; total += 1
            i = j + 1
    if args.stages:
        for tid, line in timeline.items():
            took = collections.defaultdict(list); last = None
            for when, stack in line:
                at = next((i for i, x in enumerate(stack) if args.stages in x), None)
                what = stack[at + 1] if at is not None and at + 1 < len(stack) else None
                if what != (last and last[0]):
                    if last and last[0]: took[last[0]].append((when - last[1], last[1]))
                    last = (what, when)
            for what, t in sorted(took.items(), key=lambda kv: -max(kv[1])[0])[:args.top]:
                t.sort(reverse=True)
                print("  %-60s %5d times, middle %.2f ms, longest %s" % (what[:60], len(t), t[len(t) // 2][0] / 1e6, " ".join("%.1f@%.1f" % (d / 1e6, (w - line[0][0]) / 1e9) for d, w in t[:9])))
    # Where the thread stood before a long break without samples: it was waiting or in the kernel then.
    if args.gaps:
        for tid, line in timeline.items():
            lost = collections.Counter(); times = collections.Counter()
            for (t, a), (u, b) in zip(line, line[1:]):
                if u - t > 1.5e6 and any(text in x for x in a) and any(text in x for x in b):
                    k = 0
                    while k < min(len(a), len(b)) and a[k] == b[k]: k += 1
                    where = " > ".join(a[max(0, k - 3):k]); lost[where] += (u - t) / 1e6; times[where] += 1
            for w, ms in lost.most_common(args.top): print("  %7.1f ms in %d breaks: %s" % (ms, times[w], w[:300]))
    print(len(runs), "times, ms:", " ".join("%.1f" % r for r in sorted(runs, reverse=True)[:40]))
threads = sorted(samples.items(), key=lambda kv: -sum(kv[1].values()))
groups = collections.OrderedDict()
for tid, c in threads:
    n = comms.get(tid, str(tid))
    key = "%s %d" % (n, tid)
    groups.setdefault(key, collections.Counter()).update(c)
for key, stacks in list(groups.items()):
    if args.thread and not key.startswith(args.thread): continue
    n = sum(stacks.values())
    if not args.thread and n < total * 0.03: continue
    if args.folded:
        with open(args.folded, "w") as f: f.writelines("%d\t%s\n" % (k, "\t".join(s)) for s, k in stacks.items())
        continue
    print("== %s: %d samples, %.0f%% of the process" % (key, n, 100 * n / total))
    if args.callers:
        by = collections.Counter()
        for s, k in stacks.items():
            for i, x in enumerate(s):
                if args.callers in x: by[" < ".join(s[max(0, i - 5):i + 1][::-1])] += k; break
        for x, k in by.most_common(args.top): print("  %5.1f%%  %s" % (100 * k / n, x[:260]))
        continue
    incl, own = collections.Counter(), collections.Counter()
    tree = lambda: [0, {}]
    root = tree()
    for s, k in stacks.items():
        for x in set(s): incl[x] += k
        own[s[-1]] += k
        if args.under:
            i = next((i for i, x in enumerate(s) if args.under in x), None)
            if i is None: continue
            s = s[i:]
        node = root; node[0] += k
        for x in s[:args.depth + 12]:
            node = node[1].setdefault(x, tree()); node[0] += k
    if args.only:
        incl = collections.Counter({x: k for x, k in incl.items() if x.startswith(args.only) and " sub_" not in x})
        own = collections.Counter({x: k for x, k in own.items() if x.startswith(args.only)})
    if not args.under:
        print("  -- inclusive"); [print("  %5.1f%%  %s" % (100 * k / n, x[:150])) for x, k in incl.most_common(args.top)]
        print("  -- own"); [print("  %5.1f%%  %s" % (100 * k / n, x[:150])) for x, k in own.most_common(args.top)]
    if args.rel: n = root[0] or 1; print("  %d samples under %s" % (n, args.under))
    print("  -- tree")
    def show(node, depth, prefix=""):
        for x, c in sorted(node[1].items(), key=lambda kv: -kv[1][0]):
            if 100 * c[0] / n < args.min: continue
            # A chain of single calls stays on one line.
            chain = [x]
            while len(c[1]) == 1:
                (y, nxt), = c[1].items()
                if nxt[0] < c[0] * 0.97: break
                chain.append(y); c = nxt
            text = " > ".join(z[:70] for z in (chain if len(chain) < 4 else [chain[0], "..", chain[-1]]))
            print("  %5.1f%% %s%s" % (100 * c[0] / n, "  " * depth, text))
            if depth < args.depth: show(c, depth + 1)
    show(root, 0)
