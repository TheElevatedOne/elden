# Changelog

## Unreleased

- Fixed: the game could crash when the camera turned fast, above all with far grass. The memory for a frame ran full.
- Fixed: with ray traced bounced light, the shadow of things close together flickered, above all on the head of the character.
- Fixed: with upscaling and the game's Motion Blur on, a still picture stayed on the screen.
- Added: the preset Fast for older graphics cards. Distances for objects, grass and shadows can now go down to half of the game's.
- Changed: when frame generation stays off, the log says why.

## 0.1.0

- Added: FSR 4.1 and FSR 3.1 at full resolution in place of the game's antialiasing, with adjustable sharpness and texture
  detail.
- Added: motion data for grass, bushes, trees, characters and moving objects, so that they don't smear.
- Added: FSR 3.1 frame generation, off by default.
- Added: distances for objects, grass, shadows, lights and the land, smooth animations for all characters in view, and
  shadows of up to 8192 × 8192.
- Added: sharper textures as separate downloads.
- Added: ray traced bounced light and reflections, off by default, with own ray traced shadows in place of the game's.
- Added: `Resolution = "auto"` for shadows, which keeps the game's size while rays draw the edges, and fewer updates of far
  characters and plants for the rays. Together 2 to 3 ms less per frame with ray tracing.
- Added: half as many rays for bounced light where enough is known, solid things that rays pass without asking the shader, and
  steps that run at the same time. Together 2.5 to 4 ms less per frame with ray tracing.
- Added: leaves with holes go into a second, dense step of the rays for bounced light, and plants get no rays that nobody would
  see. Together 0.2 to 0.4 ms less per frame with ray tracing.
- Fixed: with FSR 4.1 and `Upscaling` the picture could turn black and stay so, because FSR also read the part of a texture that
  nothing had been drawn into.
- Fixed: when the shadow resolution changed, the graphics card could still be drawing into the old shadow map after the game
  had deleted it, and hang. Old ones are now kept for two seconds.
- Added: FSR upscaling in three steps, off by default. Menus, sparks and glow stay in the full size.
- Added: switches for chromatic aberration and vignette, both off.
- Added: the mod asks the graphics card what it can do. Without ray tracing 1.1 or shader model 6.5 the game's own rays stay.
- Changed: no shader needs more than shader model 6.5, so that Windows 10 can run them all.
- Fixed: on cards that can't run FSR 4.1, the antialiasing stayed the game's. Now FSR 3.1 takes its place.
- Added: the presets Original, Enhanced and Ray traced, in the game's menu through ERPF.
