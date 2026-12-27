ERQL @VERSION@ - Elden Ring Quality
A better picture: FSR 4.1 or FSR 3.1 antialiasing, FSR frame generation and upscaling, longer view distances, sharper
shadows, and as an option ray traced light and reflections.

Offline only: play with Easy Anti-Cheat switched off, like with any other DLL mod.

NEEDS
- Elden Ring 1.17.2 (eldenring.exe 2.7.2.0), with Antialiasing Quality on High in the graphics settings
- Mod Engine 3 (me3): https://github.com/garyttierney/me3

INSTALL
1. Put the folder ERQL next to your .me3 profile, with all its files. me3 keeps its profiles in
   %LOCALAPPDATA%\garyttierney\me3\config\profiles on Windows and in ~/.config/me3/profiles on Linux.
2. Open the profile in a text editor and add:

   [[natives]]
   path = 'ERQL/ERQL.dll'

   Paths are relative to the profile, so any other place works with the right path.
3. Take out other mods that change the antialiasing, upscale, generate frames or change the distances (ERBetterLod,
   IncreaseAnimationDistance), since both would count.
4. Start the game through me3. The first start changes the game's shaders in the background and keeps them in
   ERQL.shaders; later starts read them from there.

SETTINGS
ERQL.toml appears in the folder at the first start. Changes are taken over while the game runs. With ERPF they are
also in the game's menu, with the presets Original, Enhanced and Ray traced.
Ray tracing needs Ray Tracing Quality on any level in the game's graphics settings.

ERQL.log in the folder says what the mod found and what your graphics card can do.

LINUX
With a Radeon RX 6000 card start the game with RADV_DEBUG=nongg, because of a bug of the driver.

Description, all settings, limitations and the source: https://github.com/TheElevatedOne/elden/tree/main/ERQL
Licenses: LICENSE.txt for ERQL.dll. The DLLs of AMD's FidelityFX SDK and of the DirectX Shader Compiler come with
licenses of their own, in licenses/, next to those of the Rust crates built into ERQL.dll.
