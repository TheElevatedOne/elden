# EldenQuality

![Static Badge](https://img.shields.io/badge/CLAUDE-VIBECODED?style=for-the-badge&logo=claude&label=VIBECODED&labelColor=%23333333&color=%23de7356)

An Elden Ring DLL mod for [me3] that gives the game a better picture. So far it replaces the game's antialiasing with AMD's
FSR 4.1 or FSR 3.1 at full resolution, and takes out the coloured edges and dark corners.

> [!WARNING]
> Offline only. Play with Easy Anti-Cheat disabled, like any other DLL mod.

- **Clean edges in motion**: leaves, grass and fences stay smooth while the camera moves, where the game shows jagged, dotted
  edges.
- **Motion for everything**: the game tells its antialiasing only how the camera and your own character move. The mod changes
  about 1,400 of the game's shaders while it runs, so that grass, bushes, trees, enemies, animals and moving objects report
  their motion too and don't smear.
- **Little cost**: FSR 4.1 takes about 1.2 ms more per frame than the game's antialiasing (RX 6750 XT, 1080p). The motion
  data has no measurable cost.
- **Live settings**: a change in the settings file, or in the game's menu through [EldenOptions], is taken over at once.

## Requirements

- Elden Ring 1.17.2 (`eldenring.exe` 2.7.2.0), with **Antialiasing Quality** on **High** in the graphics settings.
- A graphics card that AMD's library offers FSR 4.1 or 3.1 for. `EldenQuality.log` lists the versions it found.
- Four DLLs of others next to `EldenQuality.dll`:

| Files | From |
|---|---|
| `amd_fidelityfx_loader_dx12.dll`, `amd_fidelityfx_upscaler_dx12.dll` | [FidelityFX SDK][ffx], `Kits/FidelityFX/signedbin` |
| `dxcompiler.dll`, `dxil.dll` | [DirectX Shader Compiler][dxc] 1.10.2611, `bin/x64` |

## Install

Add the DLL to your `.me3` profile, with a path relative to the profile, and take out other mods that change the
antialiasing:

```toml
[[natives]]
path = "../mods/EldenQuality.dll"
```

The first start changes the shaders in the background and keeps them in `EldenQuality.shaders` next to the DLL. Later starts
read them from there.

## Settings

`EldenQuality.toml` appears next to the DLL at the first start.

| Section | Key | Default | What it does |
|---|---|---|---|
| `Antialiasing` | `Method` | `"fsr4"` | `"fsr4"` is FSR 4.1, `"fsr3"` is FSR 3.1, which costs less, `"game"` is the game's own |
| `Antialiasing` | `Sharpness` | `0.5` | Sharpening after FSR, 0 to 1. 0.5 is about as sharp as the game |
| `Antialiasing` | `TextureDetail` | `1.0` | Finer textures with FSR, 0 to 2. Too much makes them flicker |
| `Lens` | `ChromaticAberration` | `false` | The game's coloured edges towards the sides |
| `Lens` | `Vignette` | `false` | The game's dark corners |

## How it works

- The steps of a frame are found by the names their shaders had when the game was built, functions by patterns in their
  code. If something isn't found after an update of the game, only that feature stays off and the log says so.
- Each vertex shader that draws something moving is run twice in one go, the second time with the time, the wind, the bones
  and the camera of the last frame. The difference is the motion, which goes into a target of its own.
- [`motion/`](motion/) does this with the text form of the compiled shaders and needs neither the game nor Windows.

## Limitations

- **Water, fire and magic** have no motion data. The game draws sparks and glow after the antialiasing, so those are never
  smoothed.

## Building

From the repository's root, see its [README](../README.md#building):

```sh
make build        # target/x86_64-pc-windows-gnu/release/EldenQuality.dll
make shaders      # only the mod's own shaders, needs dxc
make test         # the change to the shaders, without the game
```

## Credits

- [EldenRingDLSS] by masonpetrosky, whose notes on the game's antialiasing, camera and bones saved a lot of searching.
- [FidelityFX SDK][ffx] by AMD and [DirectX Shader Compiler][dxc] by Microsoft.
- [fromsoftware-rs] by vswarte and contributors, for the game's structures.

## License

MIT, see [LICENSE](../LICENSE). The DLLs of AMD and Microsoft come with licenses of their own.

[me3]: https://github.com/garyttierney/me3
[EldenOptions]: ../EldenOptions/
[ffx]: https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK
[dxc]: https://github.com/microsoft/DirectXShaderCompiler/releases
[EldenRingDLSS]: https://github.com/masonpetrosky/EldenRingDLSS
[fromsoftware-rs]: https://github.com/vswarte/fromsoftware-rs
