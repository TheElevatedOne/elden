# Changelog

## Unreleased

- Added: one switch for the whole mod, `Enabled` in the file and Global Toggle in the menu. It works in the middle of the game, and
  so does every single repair now: nothing waits for a restart any more.
- Fixed: shadow walls were missing from the shadows, so that the sun came into buildings, for example into Stormveil Castle.
- Fixed: with Elden Mod Loader, or any loader that loads mods after the start, the game took much longer to load than without the mod
  and stuttered.
- Fixed: the shadows of the sun moved in small jerks, because its direction was only worked out every 16 frames.
- Fixed: FunnyFxrFix stopped working next to ERSF.
- Changed: locks that the game made before the mod came are taken over too.

## 0.1.0

- Added: locks and signals that work without the system.
- Added: a faster way to give memory of the graphics card back.
- Added: effects without the compiler's checks for mistakes.
- Added: light settings that are only mixed again when they change.
- Added: world shifts every 128 m instead of 32 m, with grass that follows when it is drawn.
- Added: invisible shadow walls without a search for holes, copies of the far shadows only where the camera sees them, and a
  map from above that is kept for a moment.
- Added: a faster way to pick the tufts of grass that the camera sees.
- Added: files that arrive are spread over several frames.
- Added: shaders for ray tracing are made in the background, without frames that wait for them.
- Added: shorter loading screens, without waiting between frames and for the graphics card.
- Fixed: the game deleted things that the graphics card was still using, which could hang the card.
