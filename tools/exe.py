#!/usr/bin/env python3
"""exe.py: looks things up in eldenring.exe without starting it. Addresses are relative to the module (RVA), as in the logs.

  exe.py find "48 8B ?? .."      where these bytes are in the code
  exe.py dis RVA [COUNT]         disassembles, with the names of classes and texts that are referred to
  exe.py func RVA                the whole function that holds an address
  exe.py refs RVA|"text"         which code refers to an address, or to a text (ASCII or UTF-16)
  exe.py calls RVA               which code calls a function
  exe.py class NAME              the function table of a class: "CS::CSFlipper"
  exe.py classes PATTERN         class names that match
  exe.py texts PATTERN           texts that match, with their addresses
  exe.py names FILE              prints decompiled code (tools/decompile.sh) with the known names put in
"""
import bisect, os, pickle, re, struct, sys

EXE = os.environ.get("ELDEN_EXE", os.path.expanduser("~/games/elden-ring/eldenring.exe"))
CACHE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "work", "exe-index.pkl")

data = open(EXE, "rb").read()
nt = struct.unpack_from("<I", data, 0x3C)[0]
count, optional = struct.unpack_from("<H", data, nt + 6)[0], struct.unpack_from("<H", data, nt + 0x14)[0]
BASE = struct.unpack_from("<Q", data, nt + 0x30)[0]
sections = []
for i in range(count):
    at = nt + 0x18 + optional + i * 0x28
    size, va, raw, offset = struct.unpack_from("<IIII", data, at + 8)
    flags = struct.unpack_from("<I", data, at + 0x24)[0]
    sections.append((va, size, offset, raw, data[at:at + 8].rstrip(b"\0").decode(), bool(flags & 0x20000000)))


def offset(rva):
    for va, size, off, raw, _, _ in sections:
        if va <= rva < va + min(size, raw):
            return rva - va + off
    return None


def rva_of(off):
    for va, size, o, raw, _, _ in sections:
        if o <= off < o + min(size, raw):
            return off - o + va
    return None


def text_at(rva):
    o = offset(rva)
    if o is None:
        return None
    raw = data[o:o + 160]
    end = raw.find(b"\0")
    if end >= 4 and all(32 <= c < 127 for c in raw[:end]):
        return '"%s"' % raw[:end].decode()
    wide = re.match(rb"(?:[\x20-\x7e]\0){4,}", raw)
    return 'L"%s"' % wide.group().decode("utf-16-le") if wide else None


def index():
    """Functions (from .pdata), references and classes; built once."""
    stamp = (os.path.getsize(EXE), 5)
    try:
        cached = pickle.load(open(CACHE, "rb"))
        if cached["stamp"] == stamp:
            return cached
    except (OSError, pickle.PickleError, KeyError, EOFError):
        pass
    import numpy as np
    pdata = next(s for s in sections if s[4] == ".pdata")
    entries = np.frombuffer(data, "<u4", pdata[3] // 12 * 3, pdata[2]).reshape(-1, 3)
    entries = entries[(entries[:, 0] > 0) & (entries[:, 1] > entries[:, 0])]
    entries = entries[np.argsort(entries[:, 0], kind="stable")]
    # Relative references: any 4 bytes in the code that lead into the module. Cheap and complete; the few accidents
    # show in the disassembly.
    refs_from, refs_to, calls_from, calls_to = [], [], [], []
    top = max(s[0] + s[1] for s in sections)
    for va, size, off, raw, name, code in sections:
        if not code:
            continue
        n = min(size, raw)
        body = np.frombuffer(data, "u1", n, off)
        for shift in range(4):
            words = np.frombuffer(data, "<i4", (n - shift) // 4, off + shift).astype(np.int64)
            at = np.arange(len(words), dtype=np.int64) * 4 + shift
            target = va + at + 4 + words
            before = body[np.maximum(at - 1, 0)]
            before2 = body[np.maximum(at - 2, 0)]
            branch = ((before == 0xE8) | (before == 0xE9)) & (target > 0x1000) & (target < top)
            calls_from.append((va + at - 1)[branch]); calls_to.append(target[branch])
            modrm = ((before & 0xC7) == 0x05)
            for extra in (0, 1, 2, 4):
                t = target + extra
                good = modrm & (t > 0x1000) & (t < top) & ((extra == 0) | np.isin(before2, [0x80, 0xC6, 0x81, 0xC7, 0x83, 0xF6, 0xF7, 0x6B, 0x69, 0xBA, 0x3A, 0x0F]))
                refs_from.append((va + at - 2)[good]); refs_to.append(t[good])
    f, t = np.concatenate(refs_from), np.concatenate(refs_to)
    order = np.argsort(t, kind="stable")
    cf, ct = np.concatenate(calls_from), np.concatenate(calls_to)
    corder = np.argsort(ct, kind="stable")
    # Classes.
    names = {}
    for m in re.finditer(rb"\.\?A[VU][^\0]{1,300}\0", data):
        r = rva_of(m.start())
        if r:
            names[r - 16] = m.group()[:-1].decode("latin1")
    tables = {}
    for va, size, off, raw, name, code in sections:
        if code:
            continue
        words = np.frombuffer(data, "<u8", min(size, raw) // 8, off)
        inside = np.nonzero((words > BASE) & (words < BASE + top))[0]
        for i in inside:
            locator = int(words[i]) - BASE
            o = offset(locator)
            if o is None or o + 24 > len(data):
                continue
            sig, sub, _, kind, _, own = struct.unpack_from("<IIIIII", data, o)
            if sig == 1 and own == locator and kind in names:
                tables[va + int(i) * 8 + 8] = (names[kind], sub)
    result = dict(stamp=stamp, entries=entries, refs=(t[order], f[order]), calls=(ct[corder], cf[corder]), tables=tables)
    os.makedirs(os.path.dirname(CACHE), exist_ok=True)
    pickle.dump(result, open(CACHE, "wb"))
    return result


def plain(name):
    """.?AVCSFlipper@CS@@ -> CS::CSFlipper"""
    m = re.fullmatch(r"\.\?A[VU]([\w@]+?)@@", name)
    return "::".join(reversed(m.group(1).split("@"))) if m else name


def function_of(rva):
    entries = index()["entries"]
    i = bisect.bisect_right(entries[:, 0].tolist(), rva) - 1 if not hasattr(function_of, "starts") else bisect.bisect_right(function_of.starts, rva) - 1
    if not hasattr(function_of, "starts"):
        function_of.starts = entries[:, 0].tolist()
    while i >= 0:
        start, end, info = (int(v) for v in entries[i])
        if not start <= rva < end:
            return None
        o = offset(info)
        if o is None or not (data[o] >> 3) & 4:
            return start, end
        n = data[o + 2]
        parent = struct.unpack_from("<III", data, o + 4 + 2 * (n + (n & 1)))
        rva = parent[0]
        i = bisect.bisect_right(function_of.starts, rva) - 1
    return None


def disassemble(start, end=None, limit=None):
    from capstone import CS_ARCH_X86, CS_MODE_64, Cs
    cs = Cs(CS_ARCH_X86, CS_MODE_64)
    o = offset(start)
    tables = index()["tables"]
    code = data[o:o + (end - start if end else (limit or 40) * 15)]
    for n, i in enumerate(cs.disasm(code, start)):
        if limit and n >= limit:
            break
        note = ""
        m = re.search(r"\[rip ([+-]) (0x[0-9a-f]+|\d+)\]", i.op_str)
        if m:
            target = i.address + i.size + int(m.group(2), 0) * (1 if m.group(1) == "+" else -1)
            where = next((s[4] for s in sections if s[0] <= target < s[0] + s[1]), "?")
            note = "; %x %s" % (target, where)
            if target in tables:
                note += " vtable " + plain(tables[target][0])
            else:
                t = text_at(target)
                if t:
                    note += " " + t[:100]
                elif where == ".rdata" and offset(target):
                    raw = struct.unpack_from("<I", data, offset(target))[0]
                    note += " %g" % struct.unpack("<f", struct.pack("<I", raw))[0]
        print("%8x  %-7s %s  %s" % (i.address, i.mnemonic, i.op_str, note))


def find(pattern):
    parts = [re.escape(bytes([int(b, 16)])) if "?" not in b else b"." for b in pattern.split()]
    for m in re.finditer(b"(?=" + b"".join(parts) + b")", data, re.S):
        r = rva_of(m.start())
        if r and any(s[5] and s[0] <= r < s[0] + s[1] for s in sections):
            yield r


def refs(target, table):
    import numpy as np
    to, of = index()[table]
    a, b = np.searchsorted(to, target, "left"), np.searchsorted(to, target, "right")
    return sorted(int(x) for x in of[a:b])


def show(places):
    for r in places[:60]:
        f = function_of(r)
        print("%x in %s" % (r, "%x+%x" % (f[0], r - f[0]) if f else "?"))
    if len(places) > 60:
        print("... %d in all" % len(places))


def main():
    what, arg = sys.argv[1], sys.argv[2]
    if what == "find":
        for r in find(arg):
            f = function_of(r)
            print("%x in %s" % (r, "%x+%x" % (f[0], r - f[0]) if f else "?"))
    elif what == "dis":
        disassemble(int(arg, 16), limit=int(sys.argv[3]) if len(sys.argv) > 3 else 40)
    elif what == "func":
        f = function_of(int(arg, 16))
        disassemble(*f) if f else print("no function there")
    elif what == "calls":
        show(refs(int(arg, 16), "calls"))
    elif what == "refs":
        if re.fullmatch(r"[0-9a-fA-F]{5,8}", arg):
            show(refs(int(arg, 16), "refs"))
        else:
            for needle in (b"\0" + arg.encode() + b"\0", b"\0\0" + arg.encode("utf-16-le") + b"\0\0"):
                for m in re.finditer(re.escape(needle), data):
                    r = rva_of(m.start() + (1 if len(needle) == len(arg) + 2 else 2))
                    print("text at %x" % r)
                    show(refs(r, "refs"))
    elif what == "class":
        for rva, (name, sub) in sorted(index()["tables"].items()):
            if plain(name) == arg:
                o, n = offset(rva), 0
                print("%x offset %d" % (rva, sub))
                while n < 80:
                    f = struct.unpack_from("<Q", data, o + n * 8)[0] - BASE
                    if not any(s[5] and s[0] <= f < s[0] + s[1] for s in sections) or (n and rva + n * 8 in index()["tables"]):
                        break
                    print("  %2d %x" % (n, f), end="" if n % 4 != 3 else "\n")
                    n += 1
                print()
    elif what == "classes":
        found = sorted({plain(name) for name, _ in index()["tables"].values() if re.search(arg, name, re.I)})
        print("\n".join(found[:120]))
    elif what == "texts":
        for m in re.finditer(rb"[\x20-\x7e]{4,}", data):
            if re.search(arg.encode(), m.group(), re.I) and rva_of(m.start()):
                print("%x %s" % (rva_of(m.start()), m.group()[:120].decode()))
        for m in re.finditer(rb"(?:[\x20-\x7e]\0){4,}", data):
            t = m.group().decode("utf-16-le")
            if re.search(arg, t, re.I) and rva_of(m.start()):
                print("%x L %s" % (rva_of(m.start()), t[:120]))
    elif what == "names":
        known = singletons()
        tables = index()["tables"]

        def name(m):
            rva = int(m.group(2), 16) - 0x140000000
            if rva in known:
                return "g_" + known[rva]
            if rva in tables:
                return "vtable_" + re.sub(r"\W+", "_", plain(tables[rva][0]))[:80]
            t = text_at(rva)
            if t and m.group(1) != "FUN":
                return t[:90]
            return "%s_%x" % (m.group(1), rva)
        print(re.sub(r"&?\b(FUN|DAT|PTR_FUN|PTR_DAT|LAB|UNK|PTR|PTR_LAB|s|u)_(?:\w+_)?(14[0-9a-f]{7})\b", name, open(arg).read()))
    else:
        print(__doc__)


def singletons():
    """Address of the pointer to each singleton: `mov rcx, [ptr]; test; jne; lea rcx, class; call name; ...` as the
    game's own checks have it. The class record gets its name in an initialiser: `lea rcx, name; mov [rax+38], rcx`."""
    path = CACHE + ".names"
    if os.path.exists(path):
        return pickle.load(open(path, "rb"))
    found = {}
    # mov r64,[rip+a]; test r,r; jne; lea rcx,[rip+record]; call get_name
    pattern = re.compile(rb"\x48\x8b[\x05\x0d\x15\x1d\x35\x3d](....)\x48\x85[\xc0\xc9\xd2\xdb\xf6\xff]\x75.\x48\x8d\x0d(....)\xe8(....)", re.S)
    votes = {}
    for m in pattern.finditer(data):
        r = rva_of(m.start())
        if r is None:
            continue
        pointer = r + 7 + struct.unpack("<i", m.group(1))[0]
        record = r + 19 + struct.unpack("<i", m.group(2))[0]
        votes.setdefault(record, {}).setdefault(pointer, 0)
        votes[record][pointer] += 1
    # The record's name: a function that stores the text at record+0x38 or returns a record that is a static.
    for m in re.finditer(rb"\x48\x83\xec\x28\x48\x8b\x05(....)\x48\x85\xc0\x75\x05\xe8(....)\x48\x8d\x0d(....)\x48\x89\x48\x38", data, re.S):
        r = rva_of(m.start())
        name = text_at(r + 28 + struct.unpack("<i", m.group(3))[0])
        slot = r + 11 + struct.unpack("<i", m.group(1))[0]
        found[slot] = name
    result = {}
    for record, pointers in votes.items():
        pointer = max(pointers, key=pointers.get)
        for slot, name in found.items():
            if abs(slot - record) < 0x40 and name:
                result[pointer] = name.strip('"')
    pickle.dump(result, open(path, "wb"))
    return result


if __name__ == "__main__":
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    main()
