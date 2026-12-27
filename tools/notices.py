#!/usr/bin/env python3
"""notices.py PACKAGE: the licenses of every crate that is built into one of the mods, as one text for its archive.

Takes the crates from `cargo tree` (only what goes into the Windows DLL) and their license files from the crates'
own folders. Texts that several crates share are printed once."""
import collections
import hashlib
import json
import os
import re
import subprocess
import sys

TARGET = "x86_64-pc-windows-gnu"
FILES = re.compile(r"^(licen[cs]e|copying|notice|unlicense|copyright)", re.I)


def run(*args):
    return subprocess.run(args, check=True, capture_output=True, text=True).stdout


def upwards(folder):
    """The crate's folder and those above it, as far as its own download reaches: a crate of a larger repository
    keeps its license at the top of that."""
    top = re.match(r"(.*/(?:git/checkouts/[^/]+|registry/src/[^/]+)/[^/]+)", folder)
    top = top.group(1) if top else folder
    while True:
        yield folder
        if folder == top or len(folder) <= len(top):
            return
        folder = os.path.dirname(folder)


def main():
    package = sys.argv[1]
    cargo = os.environ.get("CARGO", "cargo")
    meta = json.loads(run(cargo, "metadata", "--format-version", "1", "--filter-platform", TARGET))
    own = set(meta["workspace_members"])
    by_name = {(p["name"], p["version"]): p for p in meta["packages"]}
    used = {}
    tree = run(cargo, "tree", "-p", package, "-e", "normal", "--target", TARGET, "--prefix", "none", "--format", "{p}")
    for line in tree.splitlines():
        parts = line.split()
        if len(parts) < 2:
            continue
        crate = by_name.get((parts[0], parts[1].lstrip("v")))
        if crate and crate["id"] not in own:
            used[crate["id"]] = crate
    used = sorted(used.values(), key=lambda c: (c["name"], c["version"]))

    texts = collections.OrderedDict()
    without = []
    for crate in used:
        folder = os.path.dirname(crate["manifest_path"])
        found = False
        for place in upwards(folder):
            names = sorted(n for n in os.listdir(place) if FILES.match(n) and os.path.isfile(os.path.join(place, n)))
            for name in names:
                with open(os.path.join(place, name), encoding="utf-8", errors="replace") as f:
                    text = f.read().strip()
                key = hashlib.sha256(" ".join(text.split()).encode()).hexdigest()
                texts.setdefault(key, [text, []])[1].append(f"{crate['name']} {crate['version']}")
                found = True
            if found:
                break
        if not found:
            without.append(crate)

    out = [f"{package} contains code of these Rust crates. Their licenses follow below.", ""]
    width = max(len(f"{c['name']} {c['version']}") for c in used)
    for crate in used:
        name = f"{crate['name']} {crate['version']}"
        out.append(f"  {name:<{width}}  {crate.get('license') or 'see its text':<34} {crate.get('repository') or ''}".rstrip())
    for crate in without:
        out += ["", f"{crate['name']} {crate['version']} has no license file of its own; it is under {crate.get('license')}."]
    for text, crates in texts.values():
        out += ["", "=" * 100, "Applies to: " + ", ".join(sorted(set(crates))), "=" * 100, "", text]
    print("\n".join(out))


if __name__ == "__main__":
    main()
