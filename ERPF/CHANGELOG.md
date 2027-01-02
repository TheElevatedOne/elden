# Changelog

## Unreleased

- Fixed: with Elden Mod Loader, the mods that it loads after ERPF were missing in Mod Options. ERPF waits up to 3 seconds
  for them now.

## 0.2.0

- Changed: the mod is called ERPF (Elden Ring Preferences) now, before it was EldenOptions. Its files (`ERPF.dll`,
  `ERPF.log`, `ERPF.txt`, `include/ERPF.h`) and the exports it looks for in other mods (`ERPF_Schema`,
  `ERPF_OnConfigChanged`) carry the new name.
- Changed: the settings are in the game's own menu now (System, Game Options, Mod Options) instead of an overlay on
  <kbd>F8</kbd>. They work with the controller. Needs ERNativeUI.
- Added: finds settings files in the mod's own folder, with `_config` in the name, and without any sections.
- Added: comments decide about switches, ranges and lists.
- Added: Undo Changes and Restore Defaults for each mod. Both ask before they change anything.
- Added: presets, which set all options of a mod at once. A mod names them in its schema. They are one row that is switched
  with left and right, and shows Custom while the values are the player's own.
- Added: values are switched in their row with left and right: switches, lists of up to eight choices, and lists whose
  values count upwards. Only longer lists of names open.
- Fixed: one setting that the menu can't show no longer takes the whole page with it.
- Removed: `EldenOptions.toml`. `ERPF.txt` names mods to leave out.

## 0.1.0

- Added the Mod Options page: lists every loaded mod that has a `.toml` or `.ini` config next to its DLL, and
  edits it in game. Comments and formatting in the file are kept.
- Added a Mod Options button while the game's menu is open, and a key (<kbd>F8</kbd>) that opens the page anywhere.
- Added the `EldenOptions_OnConfigChanged` export: mods that have it apply changes without a restart.
- Added schemas, from the `EldenOptions_Schema` export or a `<dll name>.options.toml` file, for labels, ranges,
  choices and restart flags.
