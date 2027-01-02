# ERSF

![Static Badge](https://img.shields.io/badge/CLAUDE-VIBECODED?style=for-the-badge&logo=claude&label=VIBECODED&labelColor=%23333333&color=%23de7356) [![Nexus Mods](https://img.shields.io/badge/NEXUS_MODS-ERSF-da8e35?style=for-the-badge&labelColor=%23333333)](https://www.nexusmods.com/eldenring/mods/12109)

ERSF (Elden Ring Simply Fast) is an Elden Ring DLL mod for [me3] and [Elden Mod Loader] that makes the game run faster and evenly. It replaces
slow parts of the engine with code that does the same work in less time. Nothing gets simpler, smaller or shorter: the
picture stays the same.

> [!WARNING]
> Offline only. Play with Easy Anti-Cheat disabled, like any other DLL mod.

![The same second of a ride four times: 69 fps in the original game, 109 with ERSF, 58 and 64 with ray tracing](media/fps.jpg)

A minute's ride through Limgrave at 16 m/s, Ryzen 7 5700X, RX 6750 XT, 1080p, all graphics settings on Maximum. "Without" is
the game with only its limit of 60 frames per second taken away. "Ray tracing" is the game's own, on Maximum:

| | Without | With ERSF | Ray tracing, without | Ray tracing, with ERSF |
|---|---|---|---|---|
| Frames per second | 69 | 109 | 58 | 64 |
| Frame time in the middle | 14.2 ms | 9.1 ms | 16.4 ms | 14.6 ms |
| Slowest 1 % of the frames | over 21.5 ms | over 11.7 ms | over 27.2 ms | over 25.8 ms |
| Longest frame | 37 ms | 16 ms | 66 ms | 29 ms |
| Frames over 25 ms | 16 | 0 | 95 | 59 |

![Time per frame along the ride, without and with ERSF](media/ride.png)

With ray tracing the graphics card sets the pace on this PC, and the mod can't make the card faster: there it gains little
in frames per second, and takes away the longest frames.

The same goes for an older card at high settings. A player with an RX 580 reports no gain on Maximum and 76 instead of
68 frames per second on Low, at the start of Limgrave.

Frames per second standing still:

| | Without | With ERSF | Ray tracing, without | Ray tracing, with ERSF |
|---|---|---|---|---|
| First meadow in Limgrave | 73 | 106 | 54 | 55 |
| Stormveil Castle | 104 | 140 | 52 | 55 |
| Leyndell, Royal Capital | 108 | 141 | 57 | 59 |

The graphics card's time for a frame, standing still, at three places. "Fine shadows" are those of [ERQL], 8192 pixels
wide instead of the game's 4096:

| | Without | With ERSF | Fine shadows without | Fine shadows with ERSF |
|---|---|---|---|---|
| Volcano Manor | 7.5 ms | 6.0 ms | 12.9 ms | 7.9 ms |
| Leyndell, Royal Capital | 5.3 ms | 4.9 ms | 8.7 ms | 7.5 ms |
| Limgrave | 6.7 ms | 6.5 ms | 10.3 ms | 9.8 ms |

This was measured on Linux with Proton, where some of the game's calls to the system cost more than on Windows. There it has
not been tried.

## What it repairs

- **Locks and signals**: the game asks the system for each of them, and makes several for every object it loads, hundreds per
  frame. The mod keeps them in the game's own memory. This is most of the gain.
- **Memory of the graphics card**: to give a block back, the game walks through a list of all free ones. With ray tracing
  that took 1 to 2 ms per frame. When no block was left, it went on without memory and crashed, even if the graphics card was
  done with most of them. Now they are given back at that moment. The main thread also waited, 150 ms in one case, whenever a
  loading thread was just getting new memory from the system.
- **Effects**: the library for fire, spells, fog and rain was built without optimisation and with the compiler's checks for
  mistakes. Half of its time went into filling the stack with a pattern before each of its 8,400 functions.
- **Light settings**: about 500 values for light, fog and colours were mixed anew in every frame, for the time of day and all
  places nearby. Now only those are that change, and the direction of the sun in every frame.
- **Grass**: for each tuft at the border of the picture the game looked whether the camera sees it, sorted them and copied their
  places with a call for every small step, for ten thousand tufts per frame. That takes half as long now.
- **World shifts**: the game moves everything there is back to the middle of its coordinates every 32 m, which made a frame 5
  to 9 ms longer. Now it does that every 128 m, and grass follows only when it is drawn.
- **Shadow walls**: castles and dungeons are wrapped in large invisible walls that only throw shadows. The graphics card looked
  for holes in them, pixel by pixel, though they have none.
- **Shadow copies**: the far shadows of things that never move are kept, and were copied into the shadow maps of every frame, 33
  million pixels with fine shadows. Now only the part that the camera sees is.
- **Shelter map**: so that rain stays outside of buildings, the world around the camera is drawn once more from above. The
  game did that in every frame, now it keeps the map for up to 80 ms while the camera hardly moves.
- **Arriving files**: when a part of the world had been read, the game took over all its models, effects, collision and
  sounds in one frame. Now it spreads them over the next few, and goes on in the next frame with a large bundle of effects.
- **Loading**: between two frames the game waited to keep its limit, also behind a loading screen, and looked only once per
  frame which files were ready. Now it goes on at once.
- **Filling textures**: for each of the 8,000 textures and buffers of a fast travel the game made a buffer, a command list
  and an event, and then slept until the graphics card was done with that one. Now they share one buffer and few lists, and
  the card gets them in time without anyone waiting.
- **Ray tracing materials**: whenever something with a new material came near, the game made its shaders for rays anew, all of
  them, and the frame waited for that, 20 to 100 ms. Now a thread of its own does it, and the thing takes part a few frames
  later. On the ride above, with all ray tracing of [ERQL], the longest frame went from 62 to 21 ms.
- **Search for controllers**: whenever Windows reports a device that came or went, a keyboard or a headset too, the game
  stopped and searched for controllers, once for each player that has none. For a new device it also went through the list of
  all devices of the computer. A thread of its own does that now, and the game only hears of it when the controllers really
  are others than before.
- **Limit of the frame rate**: the game knows only 60 frames per second. The mod takes the rate of the display, or any other,
  and starts the frames on an even beat, so that a late one doesn't move those after it.
- **Deleted too early**: the game deletes buffers and pictures two frames after it has given them up, but draws into an old
  shadow map for some frames more when the size of the shadows changes. A graphics card that draws into memory that is gone
  can hang. Everything stays six frames longer now.

## Requirements

- Elden Ring 1.17.2 (`eldenring.exe` 2.7.2.0).
- UnlockTheFps, FromStutterFix and SetCPUAffinity aren't needed next to it: what they do is built in. FunnyFxrFix isn't needed
  either, but both work together.

## Install

Download it from [Nexus Mods](https://www.nexusmods.com/eldenring/mods/12109).

**[me3]**: put the folder `ERSF` next to your `.me3` profile and add its DLL to the profile. Paths are relative to the
profile. `load_early` lets it start before the game does, and needs me3 0.11.0 or newer:

```toml
[[natives]]
path = 'ERSF/ERSF.dll'
load_early = true
```

**[Elden Mod Loader]**: put `ERSF.dll` into the folder `mods` in the game's folder. That loader waits 5 seconds before it loads
mods. To have ERSF from the start, make a folder `mods/ERSF` with a file `load.txt` in it that contains `0`.

## Settings

Leave everything on. There is nothing to choose: all repairs are on from the start, and none of them changes the picture.

`ERSF.toml` appears next to the DLL at the first start. `Enabled` turns all repairs on or off at once. Every setting under
`Engine` is one repair, so that you can turn one off when you think it causes a problem. All of them work at once, in the
middle of the game: with [ERPF] in the game's menu, or when you save the file.

To see what the mod does for you, set the limit of the frame rate higher than what you get, stand still, and switch `Enabled`.
The limit belongs to neither side and stays as it is. Frame generation should be off for that, and if the graphics card is
busy all the time, it sets the pace with and without the mod.

![The switch for everything and one for each repair in the game's menu](media/menu.jpg)

| Section | Key | Default | What it does |
|---|---|---|---|
| | `Enabled` | `true` | All repairs under `Engine`. While it is off, the game does everything its own way |
| `Frames` | `Limit` | `display` | Most frames per second: `game` (60), `display`, or a number from `40` to `500` |
| `Engine` | `FastLocks` | `true` | Locks and signals without the system |
| `Engine` | `GpuMemory` | `true` | Gives graphics memory back without searching or waiting, and makes room when there is none |
| `Engine` | `Effects` | `true` | Leaves out the checks in the effects |
| `Engine` | `LightSettings` | `true` | Mixes light settings only when they change |
| `Engine` | `WorldShifts` | `true` | Moves the world every 128 m instead of 32 m |
| `Engine` | `ShadowWalls` | `true` | Doesn't look for holes in walls that have none |
| `Engine` | `ShadowCopies` | `true` | Copies only the visible part of the far shadows |
| `Engine` | `ShelterMap` | `true` | Keeps the map from above for a moment |
| `Engine` | `Grass` | `true` | Looks at tufts of grass in fewer steps |
| `Engine` | `Files` | `true` | Spreads files that arrive over several frames |
| `Engine` | `Loading` | `true` | Doesn't wait between frames while the game loads |
| `Engine` | `Uploads` | `true` | Fills textures and buffers without waiting for the card |
| `Engine` | `RayMaterials` | `true` | Makes the shaders for rays in the background |
| `Engine` | `Devices` | `true` | Searches for controllers in the background |
| `Engine` | `Priority` | `true` | Gives the game its turn before programs in the background |

`ERSF.log` next to the DLL says what was found and replaced.

## Known problems

- On Linux with a card of the RX 6000 series, start the game with `RADV_DEBUG=nongg`, because of [a bug of the driver][mesa].
  Without it the card can hang when the System menu is opened shortly after loading a save.
- Rarely the game loses the graphics card. By itself it doesn't notice, goes on behind a picture that stands still, and fills
  the memory. ERSF and ERQL end it then, with a message.

## How it works

- Functions are found by the names of their classes and by patterns in their code, not by address. If something isn't found
  after an update of the game, only that repair stays off and the log says so.
- Every lock is either the game's own or one of the mod's, and can change from one to the other whenever nobody has it or waits
  for it. So the mod can be turned on and off at any time, and takes over the locks that were there before it came.
- A light setting that changes quickly is mixed in every frame, one that changes slowly up to every 16th, so that no step is
  larger than half a level of 256.
- What can be tested without the game is in `core/`, for example that a list of free blocks ends up exactly as the engine's
  own code would leave it.

## Building

See the [repository's README](../README.md).

## License

MIT, see [LICENSE](../LICENSE).

[me3]: https://github.com/garyttierney/me3
[Elden Mod Loader]: https://www.nexusmods.com/eldenring/mods/117
[mesa]: https://gitlab.freedesktop.org/mesa/mesa/-/issues/16904
[ERPF]: ../ERPF/
[ERQL]: ../ERQL/
