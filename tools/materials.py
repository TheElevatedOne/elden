#!/usr/bin/env python3
"""Finds out where the game's ray tracing shaders look up the colour and the holes of every material.

  materials.py OUT

Own ray tracing meets the game's leaves, fences and hair as plain triangles. Which texture has the holes, how it is laid
over the triangle and where the vertices keep that is different from material to material, and only the game's shaders know.
This reads them (archives as in archive.py, text by dxc) and writes one line of numbers per material: FNV-1a of the name,
then the bits that `rays/materials.rs` explains.
"""
import collections
import concurrent.futures
import os
import re
import struct
import subprocess
import sys
import tempfile

import archive

HERE = os.path.dirname(os.path.abspath(__file__))
DXC = os.environ.get("DXC", os.path.join(HERE, "..", ".tools", "dxc", "bin", "dxc"))
BUNDLES = ["shaderbdle_[rt]", "shaderbdle_dlc01_[rt]", "shaderbdle_dlc02_[rt]"]
NONE = 31


def text(code):
    with tempfile.NamedTemporaryFile(suffix=".cpo") as f:
        f.write(code)
        f.flush()
        return subprocess.run([DXC, "-dumpbin", f.name], capture_output=True, text=True, check=True).stdout


class Shader:
    """Just enough of a shader's text to see what goes into what."""

    def __init__(self, code):
        t = text(code)
        self.registers = {}
        for m in re.finditer(r"^; (\S+)\s+(texture|cbuffer|sampler)\s+\S+\s+\S+\s+\S+\s+([a-z]+)(\d+)\s+\d+", t, re.M):
            self.registers[m.group(1)] = (m.group(3), int(m.group(4)))
        body = t[t.index("\ndefine void"):]
        self.body = body[:body.index("\n}")]
        self.made = {}
        self.used = collections.defaultdict(list)
        for line in self.body.split("\n"):
            m = re.match(r"\s+(%[\w.]+) = (.*)$", line)
            name, rest = (m.group(1), m.group(2)) if m else (None, line)
            rest = rest.split(" ; ")[0]
            if name:
                self.made[name] = rest
            for value in re.findall(r"%\d+", rest):
                self.used[value].append((name, rest))

    def global_(self, value):
        """The resource behind a handle or a loaded resource."""
        for _ in range(4):
            made = self.made.get(value, "")
            m = re.search(r'@(?:"[^"]*?\?([\w]+)@@[^"]*"|([\w.]+)),? ', made) if made.startswith("load") else None
            if m:
                return self.registers.get(m.group(1) or m.group(2))
            m = re.search(r"createHandleForLib[^(]*\(i32 160, .*?(%\d+)\)", made)
            if not m:
                return None
            value = m.group(1)
        return None

    def reach(self, value, depth=12):
        """Everything a value is made from."""
        seen, todo = set(), [(value, 0)]
        while todo:
            v, d = todo.pop()
            if v in seen or d > depth:
                continue
            seen.add(v)
            todo += [(x, d + 1) for x in re.findall(r"%\d+", self.made.get(v, ""))]
        return seen

    def constants(self, values, buffer):
        """Which rows of a constant buffer are among these values."""
        rows = []
        for v in values:
            m = re.search(r"cbufferLoadLegacy\.f32\(i32 59, %dx\.types\.Handle (%\d+), i32 (\d+)\)", self.made.get(v, ""))
            if m and self.global_(m.group(1)) == ("cb", buffer):
                rows.append(int(m.group(2)))
        return rows

    def samples(self):
        """Texture, sampler and row of the tiling for every texture that is read, in order."""
        for name, made in self.made.items():
            m = re.search(r"@dx\.op\.sampleLevel\.f32\(i32 62, %dx\.types\.Handle (%\d+), %dx\.types\.Handle (%\d+), float (%\d+)", made)
            if not m:
                continue
            texture, sampler = self.global_(m.group(1)), self.global_(m.group(2))
            if texture and texture[0] == "t" and texture[1] < 25:
                rows = self.constants(self.reach(m.group(3), 5), 1)
                yield name, texture[1], sampler, rows[0] if rows else None

    def tint(self, sample):
        """The row of the material's constants that the red of a texture is multiplied with."""
        todo, seen = [v for v, r in self.used[sample] if r.startswith("extractvalue") and r.endswith(", 0")], set()
        while todo:
            v = todo.pop(0)
            if v in seen or len(seen) > 12:
                continue
            seen.add(v)
            for result, rest in self.used[v]:
                if result is None or not re.match(r"(fmul|fadd|fsub|call float @dx\.op\.tertiary)", rest):
                    continue
                if rest.startswith("fmul"):
                    for other in re.findall(r"%\d+", rest):
                        m = re.match(r"extractvalue .*? (%\d+), 0$", self.made.get(other, ""))
                        if m and (rows := self.constants([m.group(1)], 3)):
                            return rows[0]
                todo.append(result)
        return None


def place(s):
    """Whether the texture coordinates are in the second vertex buffer, and whether they are 4 bytes further than usual."""
    bases = [int(b) for b in re.findall(r"phi i32 \[ (\d+), %\d+ \], \[ %\d+", s.body)]
    return "l_geomAttrib_1" in s.body, min(filter(None, bases), default=0) in (24, 8)


def holes(s):
    """Texture, row of its tiling."""
    return next(((texture, row or 0) for _, texture, _, row in s.samples()), (NONE, 0))


def colour(s):
    """Texture, row of its tiling, row of the colour it is multiplied with."""
    samples = list(s.samples())
    # The game gives textures with colours a sampler of their own.
    chosen = [x for x in samples if x[2] == ("s", 0)] or samples
    if not chosen:
        return NONE, 0, 0
    name, texture, _, row = chosen[0]
    return texture, row or 0, s.tint(name) or 0


def main(out):
    shaders = {}
    for bundle in BUNDLES:
        for _, data in archive.binder(archive.get(f"/shader/{bundle}.shaderbdlebnd.dcx")):
            for path, code in archive.binder(data):
                m = re.match(r"(.*)_RayTracing_\[(any\]_\[AO|closest\]_\[Rad)\]\.cpo$", path.rsplit("\\", 1)[-1])
                if m:
                    shaders.setdefault(m.group(1), {})[m.group(2)] = code

    def one(name):
        a, c = (Shader(code) if code else None for code in map(shaders[name].get, ("any]_[AO", "closest]_[Rad")))
        second, further = place(c or a)
        hole, hole_row = holes(a) if a else (NONE, 0)
        tex, row, tint = colour(c) if c else (NONE, 0, 0)
        bits = second | further << 1 | hole << 2 | min(hole_row, 15) << 7 | tex << 11 | min(row, 15) << 16 | min(tint, 63) << 20
        return name, bits

    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        lines = sorted((fnv(n.encode()), b, n) for n, b in pool.map(one, shaders))
    with open(out, "wb") as f:
        for key, bits, _ in lines:
            f.write(struct.pack("<II", key, bits))
    print(len(lines), "materials")
    if os.environ.get("SHOW"):
        for _, b, n in lines:
            print(f"{n:60} second {b & 1} further {b >> 1 & 1} holes t{b >> 2 & 31}/{b >> 7 & 15} colour t{b >> 11 & 31}/{b >> 16 & 15} tint {b >> 20 & 63}")


def fnv(data):
    h = 0x811C9DC5
    for b in data:
        h = (h ^ b) * 0x01000193 & 0xFFFFFFFF
    return h


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])
