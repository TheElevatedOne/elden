"""Unpacks what the game packed with Oodle, with the game's own library in Wine (`make tools` builds the helper)."""
import os
import struct
import subprocess

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "..")
GAME = os.environ.get("ELDEN_RING", os.path.join(ROOT, ".rig", "game"))
HELPER = os.path.join(ROOT, "target", "x86_64-pc-windows-gnu", "release", "oodle.exe")
_running = None


def _start():
    global _running
    if _running is None or _running.poll() is not None:
        if not os.path.exists(HELPER):
            raise FileNotFoundError("oodle.exe is missing, run `make tools`")
        env = dict(os.environ, WINEPREFIX=os.path.abspath(os.path.join(ROOT, ".rig", "wine")), WINEDEBUG="-all",
                   WINEDLLOVERRIDES="mscoree,mshtml,winemenubuilder.exe=", DISPLAY="", WAYLAND_DISPLAY="")
        os.makedirs(env["WINEPREFIX"], exist_ok=True)
        library = "Z:" + os.path.realpath(os.path.join(GAME, "oo2core_6_win64.dll")).replace("/", "\\")
        _running = subprocess.Popen(["wine", HELPER, library], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                    stderr=subprocess.DEVNULL, env=env)
    return _running


def decompress(body, size):
    p = _start()
    p.stdin.write(struct.pack("<II", len(body), size) + body)
    p.stdin.flush()
    done, = struct.unpack("<I", p.stdout.read(4))
    if done != size:
        raise ValueError("Oodle couldn't unpack this")
    return p.stdout.read(size)
