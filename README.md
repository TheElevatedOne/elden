# Elden Ring mods

![Static Badge](https://img.shields.io/badge/CLAUDE-VIBECODED?style=for-the-badge&logo=claude&label=VIBECODED&labelColor=%23333333&color=%23de7356)

DLL mods for [Elden Ring](https://store.steampowered.com/app/1245620/ELDEN_RING/) on PC, for [Mod Engine 3][me3] and [Elden Mod Loader][eml], each in
its own directory. They work alone and together:

| Mod | What it is | Download |
|---|---|---|
| [ERPF](ERPF/) | Elden Ring Preferences: a **Mod Options** page in the game's own System menu for the settings of every loaded mod, with pad, keys or mouse | [Nexus Mods][erpf], [GitHub][releases] |
| [ERQL](ERQL/) | Elden Ring Quality: FSR 4.1 antialiasing with motion data for everything that moves, FSR 3.1 frame generation and upscaling, ray traced light and reflections, longer view distances, sharper shadows | [Nexus Mods][erql], [GitHub][releases] |
| [ERSF](ERSF/) | Elden Ring Simply Fast: makes slow parts of the game's engine fast, from 69 to 109 fps on a ride through Limgrave, without a hitch over 16 ms | [Nexus Mods][ersf], [GitHub][releases] |

> [!WARNING]
> Offline only: play with Easy Anti-Cheat switched off, like with any other DLL mod.

> [!CAUTION]
> **On Linux with a card of the RX 6000 series, start the game with `RADV_DEBUG=nongg`.** Without it the card can hang when the
> System menu is opened shortly after loading a save, and the driver then has to reset it. That happened in 2 of 8 starts, and in
> none of about 45 with it. The signs are those of [a bug of the driver](https://gitlab.freedesktop.org/mesa/mesa/-/issues/16904).
> It costs 2 to 7 % of the frame rate.
>
> **Two other problems are open.** In both the game loses the graphics card and closes with a message, the desktop goes on:
> - Three times in about twelve hours of tests the driver turned down a job.
> - Once, in spite of the switch, the card read memory that wasn't there. That was with all ray tracing on, during a fast travel
>   two minutes after the start, in a test that began with an empty shader cache. A memory checker was loaded into the game as
>   well. The screen stood still for a minute until the driver had reset the card. The version of that test let go of textures
>   of the game one to three frames after the ray tracing had read them, sooner than Direct3D allows. That is repaired and may
>   have been the cause. The repaired version has since run on the card for 100 minutes with all ray tracing on, an hour of it
>   in one piece and three starts with an empty shader cache, and the fault didn't come back. It had come only once, so this
>   doesn't prove that the repair removed its cause.

Made for game version 1.17.2 (`eldenring.exe` 2.7.2.0), for Windows and for Linux with Proton, and for graphics cards of any
maker. So far they have only been tested on Linux with an AMD card (RX 6750 XT). Windows and cards by NVIDIA and Intel are
untested. The longest test was an hour of scripted play with all three mods and all ray tracing: 135 fast travels to 12 places
with a ride or a walk after each, settings changed at every one, frame generation switched on 15 times. It ended without a
fault and without an error in the logs.

## Building

Needs Rust with the `x86_64-pc-windows-gnu` target and a MinGW-w64 linker. The Makefile expects them in `.tools/rust`,
a copy of `CARGO_HOME` and `RUSTUP_HOME`. `make install` takes the DLLs of AMD's FidelityFX SDK from `FFX` and the ones of
the DirectX Shader Compiler from `DXC_WIN`; both are variables in the Makefile.

```sh
make build     # all mods, in target/x86_64-pc-windows-gnu/release/
make install   # copies them and the DLLs ERQL needs to INSTALL_DIR
make package   # the archives of a release, one per mod, in nexus/
make test      # the tests that need no game
```

Each mod has a version of its own. A tag with the mod's name and version, such as `ERQL-0.1.0`, makes GitHub build it and
publish the release, with that entry of the mod's `CHANGELOG.md` as its notes.

## Parts

| Path | What it is |
|---|---|
| `common/` | What the mods share: finding functions and classes in the game, hooks, settings, the log |
| `tools/run.sh` | A second, hidden Elden Ring for tests: own prefix, own copy of the save, no window, no sound, no network. `--cpu` lets the processor draw it (Mesa's lavapipe), so that a graphics card can't hang |
| `tools/probe/` | The DLL that drives it: loads the save, travels, sets time and weather, plays a controller, records frame times |
| `tools/exe.py`, `tools/decompile.sh`, `tools/pattern.py` | Reading the game's code, and patterns that find a function again |
| `tools/perf-tree.py`, `tools/threads.py` | Reading profiles of the running game: by function, thread and frame |
| `tools/textures/` | Makes sets of sharper textures, see its [README](tools/textures/README.md) |

## Credits

- [fromsoftware-rs][frs] by vswarte and contributors, for the game's structures. Its license forbids using the code for
  training machine learning models.
- [Mod Engine 3][me3] by Gary Tierney and contributors.
- [ERNativeUI][erui] by Flammrock, which puts rows into the game's menus.

## License

MIT, see [LICENSE](LICENSE).

[erpf]: https://www.nexusmods.com/eldenring/mods/12107
[erql]: https://www.nexusmods.com/eldenring/mods/12108
[ersf]: https://www.nexusmods.com/eldenring/mods/12109
[releases]: https://github.com/TheElevatedOne/elden/releases
[me3]: https://github.com/garyttierney/me3
[eml]: https://www.nexusmods.com/eldenring/mods/117
[frs]: https://github.com/vswarte/fromsoftware-rs
[erui]: https://github.com/Flammrock/ERNativeUI
