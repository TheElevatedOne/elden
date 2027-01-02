# ERPF

![Static Badge](https://img.shields.io/badge/CLAUDE-VIBECODED?style=for-the-badge&logo=claude&label=VIBECODED&labelColor=%23333333&color=%23de7356) [![Nexus Mods](https://img.shields.io/badge/NEXUS_MODS-ERPF-da8e35?style=for-the-badge&labelColor=%23333333)](https://www.nexusmods.com/eldenring/mods/12107)

ERPF (Elden Ring Preferences) is an Elden Ring DLL mod for [me3] and [Elden Mod Loader] that puts the settings of all your other mods into the
game's own menu: **System → Game Options → Mod Options**. They are the game's own switches, sliders, lists and text
fields, and work with controller, keyboard and mouse. It is what [Risk Of Options] is for Risk of Rain 2.

> [!WARNING]
> Offline only. Play with Easy Anti-Cheat disabled, like any other DLL mod.

![The page Mod Options with a row for each mod](media/list.jpg)

- **No setup for other mods**: any loaded DLL with a settings file next to it shows up.
- **Keeps your files readable**: only the changed value is rewritten. Comments, key order, spacing, quotes and line endings
  stay as they were.
- **Reads the comments**: the one above a key becomes its help text, and "1 = yes", "0..1", "F1..F12" or "1 = low 2 = high"
  become a switch, a range or a list.
- **The game's own rows**: values are switched in their row with left and right, like in the game's own options. Only long
  lists of names open.
- **Live changes with one function**: a mod that exports `ERPF_OnConfigChanged` gets each change as it happens.
  There is nothing to link and no load order to get right.

## Sections

- **[Requirements](#requirements)**
- **[Install](#install)**
- **[Using it](#using-it)**
- **[For mod authors](#for-mod-authors)**
  - [Live changes](#live-changes)
  - [Schema](#schema)
- **[Limitations](#limitations)**
- **[Building](#building)**
- **[Credits](#credits)**

## Requirements

- Elden Ring 1.17.2 (`eldenring.exe` 2.7.2.0).
- [me3] (Mod Engine 3) or [Elden Mod Loader].
- [ERNativeUI] 1.3.0 or newer, which makes the rows in the game's menu.

## Install

Download it from [Nexus Mods](https://www.nexusmods.com/eldenring/mods/12107).

**[me3]**: put the folder `ERPF` next to your `.me3` profile and add its DLL to the profile, after ERNativeUI. Paths are
relative to the profile:

```toml
[[natives]]
path = 'ERNativeUI.dll'

[[natives]]
path = 'ERPF/ERPF.dll'
```

Put ERPF last: it looks for the other mods right after it was loaded.

**[Elden Mod Loader]**: put `ERPF.dll` into the folder `mods` in the game's folder, where `ERNativeUI.dll` and
`ERNativeUI.ini` are too. That loader loads the mods one after another, so ERPF waits up to 3 seconds for the DLLs in
`mods` that come after it. A mod that comes later than that is missing in Mod Options, and `ERPF.log` names it.

`ERPF.log` next to the DLL says which mods and files were found. To leave a mod out, write the name of its DLL into
`ERPF.txt` next to `ERPF.dll`, one per line.

## Using it

![A page with sliders and switches](media/page.jpg)

- Every mod has a page, and larger sections of its settings file have a page of their own.
- A change is saved a quarter of a second after the last step. The help line says **Needs a restart.** where the mod
  reads its settings only when the game starts.
- Switches, lists of up to eight choices and lists whose values count upwards, like a frame rate, are switched in their row
  with left and right. Ranges and long lists of short numbers are sliders. Only a longer list of names opens.
- Mods that describe presets have a row **Preset**. Switching it sets all of the mod's options at once. It shows **Custom**
  while the values are your own, and switching back to **Custom** brings those back.
- **Undo Changes** puts back what the mod's file said when the game was started. Mods that describe themselves can also have
  **Restore Defaults**. Both ask before they change anything.
- Changes made to a file outside the game show up after about two seconds.
- The game's own **Defaults** button doesn't touch the mods' settings.
- Mods that already have a page through ERNativeUI, like AutoPickup, are left out.

![The page of ERQL: the row Preset is switched with left and right, the buttons under it open more pages](media/preset.jpg)

## For mod authors

Your mod shows up if its settings are in one of these places next to `MyMod.dll`, as `.toml`, `.ini` or `.cfg`:
`MyMod.toml`, `MyMod_config.toml`, `MyMod.config.toml`, `MyMod/config.toml`, `MyMod/MyMod.toml`, `MyMod/settings.toml`.

| Value in the file | Row in the menu |
|---|---|
| `true` / `false`, or 0 and 1 where the comment or the name says so | switch |
| number | slider: the range from the schema or the comment, else from 0 to about four times the value |
| string | text field of up to 35 characters, or a list if the schema or the comment names the choices |
| array of three numbers | colour, with `Kind = "color"` |
| anything else | shown, but can only be changed in the file |

### Live changes

Export this function from your DLL. ERPF finds it with `GetProcAddress`, so you link nothing, and your
mod behaves the same when ERPF isn't installed. The C header is [`include/ERPF.h`](include/ERPF.h).

```c
int ERPF_OnConfigChanged(const char *config_path, const char *section,
                                 const char *key, const char *value);
```

- It's called once per changed option, **after** the new value is in the file. Re-reading your whole config
  is a fine way to handle it.
- `section` is the INI section or TOML table (`"Lod"`, `"Lod.Grass"`), or `""` for keys outside any.
- `value` is the new value as text: `true`, `12`, `1.5`, a string without its quotes, or `[1.0, 0.5, 0.0]`.
- Return nonzero if the change took effect, or 0 if it needs a restart.
- It runs on an ERPF thread, never on the game's main thread, and calls never overlap. All strings
  are UTF-8 and only valid during the call.

In Rust:

```rust
use std::ffi::{CStr, c_char};

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ERPF_OnConfigChanged(
    _path: *const c_char,
    _section: *const c_char,
    key: *const c_char,
    _value: *const c_char,
) -> i32 {
    let key = unsafe { CStr::from_ptr(key) }.to_string_lossy();
    config::reload(); // your own loader, storing into a RwLock or atomics
    i32::from(key != "SomethingReadOnlyAtStartup")
}
```

### Schema

A schema is optional. It's TOML, and comes from one or both of these places:

- your DLL exports `const char *ERPF_Schema(void)`, returning a null-terminated string that stays
  valid while the game runs (a string literal);
- a `<dll name>.options.toml` file next to the DLL. Players can write one for a mod that has none. Its keys
  win over the export's.

```toml
Name = "Better LOD"              # name in the list; default: the DLL's name
Description = "Pushes out LOD."  # default: the comment block at the top of the config
Config = "ERBetterLod.toml"      # path relative to the DLL; default: see above
Restart = false                  # default for every option; without the export, all need a restart
Hidden = false                   # true leaves the mod out of the menu

[Section.Lod]                    # Section.<table or INI section>
Label = "Level of detail"
Description = "Shown while the section's row is selected."
Hidden = false

[Option.Lod.ModelLodScale]       # Option.<section>.<key>; Option.<key> for keys outside sections
Label = "Model LOD"              # default: the key split into words, "Model Lod Scale"
Description = "Overrides the comment above the key."
Min = 0.25
Max = 8.0
Step = 0.05
Default = 2.0                    # gives the mod a Restore Defaults button
Restart = true                   # this one needs a restart even with the export
Hidden = false

[Option.General.InjectAt]
Choices = ["ui", "present"]
ChoiceLabels = ["Before the HUD", "After the HUD"]

[Option.Blending.SkyColor]
Kind = "color"                   # for arrays of 3 or 4 floats from 0 to 1

[[Preset]]                       # one choice of the row "Preset", which sets many options at once
Name = "Far"
Description = "Everything as detailed as possible."
[Preset.Values.Lod]              # Preset.Values.<section>, with values for as many of its keys as you like
ModelLodScale = 8.0
```

## Limitations

- **A row in Game Options, not a tab of its own.** ERNativeUI 1.3.0 can add tabs only on the title screen. In the world the
  menu has a ninth one, Quit Game, and an added tab then doesn't appear and empties the Graphics page.
- **The help line holds about 100 characters**, so long comments are cut after a whole sentence.
- **Pages lie on top of each other.** Behind a page you can faintly see the title and the rows of the one before.
- **Guessed ranges.** Without a schema or a range in the comment a slider can't know what a mod accepts. Values outside of
  it can still be written into the file; the slider always has the one from the file.
- **Files that UltimatePassiveRegeneration watches.** On Wine, a change to a file with an odd-length name in its folder
  aborts the game. When both run on Wine, mods with such a file in that folder are left out.

## Building

From the repository's root, see its [README](../README.md#building):

```sh
make build        # target/x86_64-pc-windows-gnu/release/ERPF.dll
make test         # reading and writing settings files, without the game
```

| Part | Path | What it is |
|---|---|---|
| DLL | `src/` | finds mods, builds the pages, saves changes, calls the exports |
| Core | `core/` | editing TOML and INI, reading comments and schemas. No game needed |
| Header | `include/ERPF.h` | the API for C and C++ mods |

## Credits

- [ERNativeUI] by Flammrock, for the rows in the game's menu.
- [toml_edit], for changing TOML files without losing their comments.

[me3]: https://github.com/garyttierney/me3
[Elden Mod Loader]: https://www.nexusmods.com/eldenring/mods/117
[Risk Of Options]: https://thunderstore.io/package/Rune580/Risk_Of_Options/
[ERNativeUI]: https://github.com/Flammrock/ERNativeUI
[toml_edit]: https://github.com/toml-rs/toml
