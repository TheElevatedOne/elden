# EldenSilk

![Static Badge](https://img.shields.io/badge/CLAUDE-VIBECODED?style=for-the-badge&logo=claude&label=VIBECODED&labelColor=%23333333&color=%23de7356)

An Elden Ring DLL mod for [me3] that makes the game run faster and evenly. It replaces slow parts of the engine with code
that does the same work in less time. Nothing gets simpler, smaller or shorter: the picture stays the same.

> [!WARNING]
> Offline only. Play with Easy Anti-Cheat disabled, like any other DLL mod.

A minute's ride through Limgrave at 16 m/s, Ryzen 7 5700X, RX 6750 XT, 1080p, all graphics settings on Maximum, without the
game's 60 fps limit:

| | Without | With EldenSilk |
|---|---|---|
| Frames per second | 70 | 110 |
| Frame time in the middle | 13.9 ms | 9.0 ms |
| Slowest 1 % of the frames | over 20.1 ms | over 11.5 ms |
| Longest frame | 37 ms | 17 ms |
| Frames over 25 ms | 13 | 0 |

This was measured on Linux with Proton, where some of the game's calls to the system cost more than on Windows. There it has
not been tried.

## What it repairs

- **Locks and signals**: the game asks the system for each of them, and makes several for every object it loads, hundreds per
  frame. The mod keeps them in the game's own memory. This is most of the gain.
- **Memory of the graphics card**: to give a block back, the game walks through a list of all free ones. With ray tracing
  that took 1 to 2 ms per frame.
- **Effects**: the library for fire, spells, fog and rain was built without optimisation and with the compiler's checks for
  mistakes. Half of its time went into filling the stack with a pattern before each of its 8,400 functions.
- **Light settings**: about 500 values for light, fog and colours were mixed anew in every frame, for the time of day and all
  places nearby. Now only those are that change.
- **World shifts**: the game moves everything there is back to the middle of its coordinates every 32 m, which made a frame 5
  to 9 ms longer. Now it does that every 128 m, and grass follows only when it is drawn.

## Requirements

- Elden Ring 1.17.2 (`eldenring.exe` 2.7.2.0).
- For more than 60 fps, a mod that takes the game's limit away.

## Install

Add the DLL to your `.me3` profile, with a path relative to the profile. `load_early` lets it start before the game has made
its first locks:

```toml
[[natives]]
path = "../mods/EldenSilk.dll"
load_early = true
```

## Settings

`EldenSilk.toml` appears next to the DLL at the first start. Every setting is one repair, so that you can turn one off when
you think it causes a problem. With [EldenOptions] they are also in the game's menu.

| Section | Key | Default | What it does | Applies |
|---|---|---|---|---|
| `Engine` | `FastLocks` | `true` | Locks and signals without the system | after a restart |
| `Engine` | `GpuMemory` | `true` | Gives graphics memory back without searching | after a restart |
| `Engine` | `Effects` | `true` | Leaves out the checks in the effects | after a restart |
| `Engine` | `LightSettings` | `true` | Mixes light settings only when they change | at once |
| `Engine` | `WorldShifts` | `true` | Moves the world every 128 m instead of 32 m | at once |

`EldenSilk.log` next to the DLL says what was found and replaced.

## How it works

- Functions are found by the names of their classes and by patterns in their code, not by address. If something isn't found
  after an update of the game, only that repair stays off and the log says so.
- Locks that the game made before the mod was there go on as before. Both kinds work next to each other.
- A light setting that changes quickly is mixed in every frame, one that changes slowly up to every 16th, so that no step is
  larger than half a level of 256.
- What can be tested without the game is in `core/`, for example that a list of free blocks ends up exactly as the engine's
  own code would leave it.

## Building

See the [repository's README](../README.md).

## License

MIT, see [LICENSE](../LICENSE).

[me3]: https://github.com/garyttierney/me3
[EldenOptions]: ../EldenOptions/
