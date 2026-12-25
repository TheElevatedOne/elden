# Texture sets

Makes a set of sharper textures for Elden Ring that runs well: only the textures that are too coarse where you see them, each
only as large as it needs to be, in the formats of the game's own ones. The result is a folder for an `[[package]]` entry of an `.me3` profile.
There are no textures in this repository.

```sh
make textures
target/x86_64-unknown-linux-gnu/release/textures build PLAN GAME OUT SET...
```

| Argument | What it is |
|---|---|
| `PLAN` | A text file with one texture per line: package, texture, width, height, format (`bc1`, `bc7`) |
| `GAME` | The game's own packages, unpacked with `tools/archive.py` |
| `OUT` | Where the new packages go. What is there already stays, so a run can be stopped and started again |
| `SET...` | Unpacked texture mods to take larger pictures from. The first one that has a texture counts |

Textures that no set has are enlarged by a model of your own, for example one from [OpenModelDB]:

```sh
UPSCALER="python tools/textures/upscale.py MODEL.safetensors" target/x86_64-unknown-linux-gnu/release/textures build ...
```

`upscale.py` needs PyTorch, safetensors and spandrel. `THREADS` limits how many processor threads are used.

- Brightness is matched to the game's texture of the same name, since some sets were saved with another curve.
- Textures with holes, like leaves, keep the shape of their holes in all smaller sizes, so that trees don't thin out in the
  distance.

| Command | What it shows |
|---|---|
| `textures show FILE NAME LEVEL OUT` | A texture as a picture (`.ppm`) |
| `textures holes GAME` | How much of every colour texture is there and not a hole |
| `textures compare GAME SET` | How the textures of a set differ from the game's |

[OpenModelDB]: https://openmodeldb.info
