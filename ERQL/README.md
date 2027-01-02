# ERQL

![Static Badge](https://img.shields.io/badge/CLAUDE-VIBECODED?style=for-the-badge&logo=claude&label=VIBECODED&labelColor=%23333333&color=%23de7356) [![Nexus Mods](https://img.shields.io/badge/NEXUS_MODS-ERQL-da8e35?style=for-the-badge&labelColor=%23333333)](https://www.nexusmods.com/eldenring/mods/12108)

ERQL (Elden Ring Quality) is an Elden Ring DLL mod for [me3] and [Elden Mod Loader] that gives the game a better picture. It replaces
the game's antialiasing with AMD's FSR 4.1 or FSR 3.1 at full resolution, doubles the frame rate with FSR frame
generation, shows more detail in the distance with sharper shadows, and takes out the coloured edges and dark corners.
As an option it adds ray traced light and reflections, and FSR upscaling to pay for them. [Sharper textures](#textures) are
separate downloads.

> [!WARNING]
> Offline only. Play with Easy Anti-Cheat disabled, like any other DLL mod.

![Trees in the distance at the first meadow, enlarged 2.5 times: dotted in the original game, smooth with ERQL](media/compare-trees.jpg)

- **Clean edges in motion**: leaves, grass and fences stay smooth while the camera moves, where the game shows jagged, dotted
  edges.
- **Motion for everything**: the game tells its antialiasing only how the camera and your own character move. The mod changes
  about 1,400 of the game's shaders while it runs, so that grass, bushes, trees, enemies, animals and moving objects report
  their motion too and don't smear.
- **Frame generation**: FSR 3.1 shows a computed picture between every two of the game's, evenly spaced (within 0.7 ms at
  130 pictures per second). HUD, menus and overlays of other mods stay sharp. It can be switched while the game runs.
- **More in the distance**: objects, grass, shadows, lamps and fires reach further, and all characters in view move in every
  frame, where the game does that for ten.
- **Sharper shadows**: the sun's and the moon's at up to 8192 × 8192 per range, where the game's Maximum is 4096.
- **Ray traced light**: optional bounced light, and reflections on water, metal and polished stone that also show what is
  outside of the picture. They run in the scene that the game builds for its own ray tracing, which only makes shadows.
- **Little cost**: FSR 4.1 takes about 1.2 ms more per frame than the game's antialiasing (RX 6750 XT, 1080p). The motion
  data has no measurable cost.
- **Sharper textures**: 4,941 textures at two or four times the size per side, as [separate downloads](#textures).
- **Live settings**: a change in the settings file, or in the game's menu through [ERPF], is taken over at once.

![Leaves against the sky while the character runs, enlarged three times: speckled in the original game, clean with ERQL](media/compare-motion.jpg)

## Requirements

- Elden Ring 1.17.2 (`eldenring.exe` 2.7.2.0), with **Antialiasing Quality** on **High** in the graphics settings.
- [me3] (Mod Engine 3) or [Elden Mod Loader]. The textures need me3.
- Any graphics card that the game runs on. The mod asks the card what it can do and leaves out what it can't, and
  `ERQL.log` says what it found. FSR 4.1 only runs on some cards. On the others FSR 3.1 takes its place.
- Tested only on Linux with an AMD card (RX 6750 XT). Windows and cards by NVIDIA and Intel are untested.
- Four DLLs of others next to `ERQL.dll`. A release has them in its folder:

| Files | From |
|---|---|
| `amd_fidelityfx_loader_dx12.dll`, `amd_fidelityfx_upscaler_dx12.dll`, `amd_fidelityfx_framegeneration_dx12.dll` | [FidelityFX SDK][ffx] 2.4.0, `Kits/FidelityFX/signedbin` |
| `dxcompiler.dll` | [DirectX Shader Compiler][dxc] 1.10.2611, `bin/x64` |

## Install

Download it from [Nexus Mods](https://www.nexusmods.com/eldenring/mods/12108). Take out other mods that change the
antialiasing, upscale, generate frames or change the distances (ERBetterLod, IncreaseAnimationDistance), since both
would count.

**[me3]**: put the folder `ERQL` next to your `.me3` profile, with all its files, and add its DLL to the profile. Paths
are relative to the profile:

```toml
[[natives]]
path = 'ERQL/ERQL.dll'
```

**[Elden Mod Loader]**: put the five DLLs from the folder `ERQL` into the folder `mods` in the game's folder. Then make
a folder `mods/ERQL` with a file `load.txt` in it that contains `0`. That loader waits 5 seconds before it loads mods,
which is too late for ERQL: without the file FSR, upscaling, frame generation and ray tracing stay off, and `ERQL.log`
says so.

The first start changes the shaders in the background and keeps them in `ERQL.shaders` next to the DLL. Later starts
read them from there.

### Textures

![Ground and wood close up in the game: blurred with the original textures, sharp with both downloads](media/compare-textures.jpg)

4,941 textures of the world and its creatures, the DLC's too, that are blurry when you stand close to them, at two or four times
the size per side. Take both downloads for the whole set:

| Download | Size | Unpacked | What it is |
|---|---|---|---|
| [ERQL-Textures-Upscaled.zip][upscaled] | 7.5 GB | 10 GB | 2,209 textures, the game's own enlarged by an AI model. Most of the DLC's are in here |
| [ERQL-Textures-Pack.zip][pack] | 9.1 GB | 11 GB | 2,732 textures made from [Texture Improvement] by Bardo. Use it in place of that mod, not beside it |

They are loaded by me3, since Elden Mod Loader only loads DLLs. Put their folders next to your profile too, and add the
ones you downloaded:

```toml
[[package]]
id = "ERQL-Textures-Upscaled"
path = "ERQL-Textures-Upscaled"

[[package]]
id = "ERQL-Textures-Pack"
path = "ERQL-Textures-Pack"
```

Both together need about 1 GB more video memory. They took 1 to 2 of 90 frames per second (RX 6750 XT, 1080p), and loading takes
as long as before. Each also works alone, and without ERQL. The program that made them is in [`tools/textures/`](../tools/textures/).

## Settings

`ERQL.toml` appears next to the DLL at the first start. With [ERPF] everything is also in the game's menu, with
four presets that set all of it at once:

![The mod's page in the game's menu, with its presets and sections](media/menu.jpg)

| Preset | What it sets |
|---|---|
| Original | The picture as the game makes it by itself |
| Fast | For older graphics cards: fewer pixels with FSR 3.1, and grass, shadows and detail end sooner than in the game |
| Enhanced | The defaults below |
| Ray traced | The defaults with `BouncedLight` and `Reflections` on. Needs **Ray Tracing Quality** on any level in the game's graphics settings |

What the presets cost, in frames per second while standing, on an RX 6750 XT with a Ryzen 7 5700X at 1080p with all graphics
settings on Maximum, without [ERSF]:

| Place | The game alone | Enhanced | The game's ray tracing | Ray traced |
|---|---|---|---|---|
| First meadow in Limgrave | 73 | 59 | 54 | 55 |
| Gatefront | 92 | 81 | 56 | 73 |
| Liurnia of the Lakes | 91 | 83 | 68 | 70 |

With [ERSF] beside it, Enhanced ran 22 to 42 % faster than the game alone at the four places of the table under
[Ray tracing](#ray-tracing).

| Section | Key | Default | What it does |
|---|---|---|---|
| `Antialiasing` | `Method` | `"fsr4"` | `"fsr4"` is FSR 4.1, `"fsr3"` is FSR 3.1, which costs less, `"game"` is the game's own |
| `Antialiasing` | `Upscaling` | `"off"` | Draws the scene smaller and lets the antialiasing fill in the rest: `"quality"` has 44 % of the pixels, `"balanced"` 35 %, `"performance"` 25 % |
| `Antialiasing` | `Sharpness` | `0.5` | Sharpening after FSR, 0 to 1. 0.5 is about as sharp as the game |
| `Antialiasing` | `TextureDetail` | `1.0` | Finer textures with FSR, 0 to 2. Too much makes them flicker |
| `FrameGeneration` | `Enabled` | `false` | A computed picture between every two of the game's |
| `Distance` | `Objects` | `2.0` | How much further away objects keep their detailed model and textures, 0.5 to 4 |
| `Distance` | `DrawDistance` | `1.5` | How much further away objects are there at all, 0.5 to 4 |
| `Distance` | `Grass` | `1.5` | How much further away grass grows, 0.5 to 4 |
| `Distance` | `Shadows` | `1.5` | How much further away objects have a shadow, 0.5 to 4 |
| `Distance` | `Lights` | `2.0` | How much further away lamps, fires and smoke are seen, 1 to 4 |
| `Distance` | `Land` | `1.0` | How much further away the land and its buildings are there in full detail, 1 to 2 |
| `Distance` | `Animations` | `true` | All characters in view move in every frame |
| `Distance` | `Steady` | `true` | Keeps the game from shortening distances when the frame rate falls |
| `Shadows` | `Resolution` | `"auto"` | `"game"` is 4096, `"6144"` needs 400 MB more video memory, `"8192"` 580 MB more. `"auto"` is 8192, and the game's own while rays draw the edges of the shadows |
| `RayTracing` | `BouncedLight` | `false` | Things light up what is next to them, and corners get darker |
| `RayTracing` | `Reflections` | `false` | Water, metal, polished stone and wet ground mirror what is really around them |
| `RayTracing` | `Shadows` | `true` | The soft shadows of the game's own ray tracing in less time. `false` leaves them to the game, or takes the usual ones while one of the other two is on |
| `Lens` | `ChromaticAberration` | `false` | The game's coloured edges towards the sides |
| `Lens` | `Vignette` | `false` | The game's dark corners |

### Distance and shadows

- 1 is always the game's own distance. The factors apply to every kind of object, so what the game shows at 100 m reaches to
  200 m with 2.
- `Grass` and a part of `DrawDistance` take effect after the next fast travel.
- With `Grass` above 1 the game also gets more room for its grass: what it keeps loaded (12 MB by itself), what it loads in
  one frame and what it draws in one frame all grow with the ground that the grass now stands on. Without that, patches of
  grass near you were missing while you rode.
- `Lights` needs **Lighting Quality** and **Effects Quality** on **Maximum**, `Resolution` needs **Shadow Quality** on
  **Maximum**: the mod raises what Maximum means.
- With the defaults all of this takes about 0.6 ms more per frame (RX 6750 XT, 1080p). `Land` costs the most, 1 to 1.5 ms
  with 2, since whole squares of 256 m are loaded in addition.

### Ray tracing

![Plants in the shade, enlarged: dark with the game's ray tracing, lit by what is around them with ERQL's bounced light](media/compare-rays-shade.jpg)

![The gate at Gatefront: with bounced light the inside of the arch and the bush beside it are in deeper shade](media/compare-rays-gate.jpg)

- Needs a card with ray tracing 1.1 (DirectX 12 Ultimate), and **Ray Tracing Quality** in the game's graphics settings on any
  level. On Windows 10 it needs version 2004 or newer. If something is missing, the game's own rays stay, and
  `ERQL.log` says what it was.
- While one of the effects is on, the mod's rays take the place of the game's. They find the same shadows in about a third of
  the time, so that all three effects together cost less than the game's ray tracing alone:

| RX 6750 XT, 1080p, with ERSF, frames per second | Off | The game's | `Shadows` alone | All three |
|---|---|---|---|---|
| First meadow in Limgrave | 82 | 45 | 76 | 68 |
| Gatefront | 116 | 45 | 88 | 73 |
| Stormveil Castle | 113 | 47 | 100 | 81 |
| Leyndell, Royal Capital | 131 | 57 | 110 | 85 |

![The table above as a chart: the mod's rays are faster than the game's at all four places](media/rays.png)

- With `Upscaling` the rays get fewer pixels too, which saves the most:

| RX 6750 XT, 1080p, all three effects, time per frame on the card | Off | Quality | Balanced | Performance |
|---|---|---|---|---|
| Church of Elleh | 13.1 ms | 10.3 ms | 9.9 ms | 9.4 ms |

- Characters and plants get their new pose for the rays less often the farther away they are: beyond 60 m in every 8th frame,
  plants in every 32nd. Where they are is always up to date.
- A place that is made of enough rays already gets a new one for its bounced light only in every second frame.
- Things keep what the rays need to know only if one of the effects is on when they are loaded. After the preset **Original**
  take a fast travel.

### Frame generation

- It adds input delay of about half a frame, and works best from 50 drawn frames per second upwards.
- While it is on, the game draws at most half as many frames as the monitor shows: 72 at 144 Hz.
- The game's own limit of 60 frames gives 120 pictures. For more, use ERSF or another mod that takes the limit away.
- In full screen the monitor keeps its refresh rate, where the game alone sets it to 60 Hz.
- If it stays off, `ERQL.log` says why. Usual reasons: Antialiasing Quality isn't High in the game's graphics settings, the
  file `amd_fidelityfx_framegeneration_dx12.dll` isn't next to `ERQL.dll`, another program such as an overlay holds on to the
  game's picture, or the mod was loaded after the game's first picture.

## How it works

- The steps of a frame are found by the names their shaders had when the game was built, functions by patterns in their
  code. If something isn't found after an update of the game, only that feature stays off and the log says so.
- Each vertex shader that draws something moving is run twice in one go, the second time with the time, the wind, the bones
  and the camera of the last frame. The difference is the motion, which goes into a target of its own.
- [`motion/`](motion/) does this with the text form of the compiled shaders and needs neither the game nor Windows.
- For ray tracing the mod's own shaders look up the game's scene, textures and G-buffer through the game's descriptor heap.
  The game leaves solid surfaces without their textures there, because its shadows don't need them. The mod stops that.
- The game tells the card that every triangle may have holes, so each ray asks the shader about every wall. The mod marks
  what is solid by its material, and leaves out what rays don't see anyway, such as the layers of fur.
- The card works on 32 rays at once, and all of them wait for the slowest. So the rays for bounced light take every leaf for
  solid at first. The ones that met a hole in it go on together in a second step.
- Steps that don't need each other run at the same time: the rays for light, reflections and hidden places, and the new
  poses of all characters and plants, which the game does one after the other.
- The light of places that the camera doesn't see is remembered in cells of space, and worked out for a few in each frame.
- The game's water looks for reflections in the picture. Its shaders are changed so that they write down the waves instead,
  and rays do the looking.
- The game draws into pictures of the mod instead of its window. The mod hands them to an ordinary swap chain or to AMD's,
  so the two can change places at any time.

- The engine can draw the scene smaller than the window and bring it up to size in its antialiasing, but never does so on PC.
  The mod asks for it. Sparks and glow come after that step in the full size, so the mod spreads depth, motion and glow
  over the whole picture for them.

## Limitations

- **On Linux with a card of the RX 6000 series**, start the game with `RADV_DEBUG=nongg`. Without it a bug of the driver can hang
  the card, see the [README of the repository](../README.md).
- **Rarely the game loses the graphics card**: three times in about twelve hours of tests, and once more in a test that began
  with an empty shader cache, where the card stood still for a minute during a fast travel with all ray tracing on. The game
  closes with a message then, and `ERQL.log` says how much video memory was in use. For the last case a cause was found
  and repaired (textures of the game were let go of too soon after the ray tracing had read them). The repaired version has
  since run for 100 minutes with all ray tracing on, an hour of it in one piece, and the fault didn't come back. The cause of
  the other three isn't known.
- **While you ride fast, grass can appear a moment late**, as in the game itself, which loads it in the background. With
  `Grass` above 1 there is more of it to load.
- **Grass** isn't in the scene that the game builds for rays. It has no bounced light of its own and no ray traced shadow, but
  its usual shadow stays. Water mirrors it where the picture shows it.
- **Water, fire and magic** have no motion data. The game draws sparks and glow after the antialiasing, so those are never
  smoothed.

## Building

From the repository's root, see its [README](../README.md#building):

```sh
make build        # target/x86_64-pc-windows-gnu/release/ERQL.dll
make shaders      # only the mod's own shaders, needs dxc
make test         # the change to the shaders, without the game
```

## Credits

- [EldenRingDLSS] by masonpetrosky, whose notes on the game's antialiasing, camera and bones saved a lot of searching.
- [FidelityFX SDK][ffx] by AMD and [DirectX Shader Compiler][dxc] by Microsoft.
- [fromsoftware-rs] by vswarte and contributors, for the game's structures.
- [Texture Improvement] by Bardo, which the second texture download is made from.
- [UltraSharpV2] by Kim2091 (CC BY-NC-SA 4.0), the model that enlarged the textures. The textures are FromSoftware's.

## License

MIT, see [LICENSE](../LICENSE). The DLLs of AMD and Microsoft come with licenses of their own.

[me3]: https://github.com/garyttierney/me3
[Elden Mod Loader]: https://www.nexusmods.com/eldenring/mods/117
[ERPF]: ../ERPF/
[ERSF]: ../ERSF/
[upscaled]: https://downloads.elevated.red/files/ERQL-Textures-Upscaled.zip
[pack]: https://downloads.elevated.red/private/998ab62a80143e052c35c119807b873f/ERQL-Textures-Pack.zip
[Texture Improvement]: https://www.nexusmods.com/eldenring/mods/2431
[UltraSharpV2]: https://openmodeldb.info/models/4x-UltraSharpV2
[ffx]: https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK
[dxc]: https://github.com/microsoft/DirectXShaderCompiler/releases
[EldenRingDLSS]: https://github.com/masonpetrosky/EldenRingDLSS
[fromsoftware-rs]: https://github.com/vswarte/fromsoftware-rs
