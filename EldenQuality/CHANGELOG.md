# Changelog

## 0.1.0

- Added: FSR 4.1 and FSR 3.1 at full resolution in place of the game's antialiasing, with adjustable sharpness and texture
  detail.
- Added: motion data for grass, bushes, trees, characters and moving objects, so that they don't smear.
- Added: FSR 3.1 frame generation, off by default.
- Added: distances for objects, grass, shadows, lights and the land, smooth animations for all characters in view, and
  shadows of up to 8192 × 8192.
- Added: ray traced bounced light and reflections, off by default, with own ray traced shadows in place of the game's.
- Added: `Resolution = "auto"` for shadows, which keeps the game's size while rays draw the edges, and fewer updates of far
  characters and plants for the rays. Together 2 to 3 ms less per frame with ray tracing.
- Fixed: changing the shadow resolution while playing could hang the graphics card on Linux.
- Added: FSR upscaling in three steps, off by default. Menus, sparks and glow stay in the full size.
- Added: switches for chromatic aberration and vignette, both off.
