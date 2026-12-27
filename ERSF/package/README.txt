ERSF @VERSION@ - Elden Ring Simply Fast
Makes slow parts of the game's engine fast. The picture stays the same.

Offline only: play with Easy Anti-Cheat switched off, like with any other DLL mod.

NEEDS
- Elden Ring 1.17.2 (eldenring.exe 2.7.2.0)
- Mod Engine 3 (me3) 0.11.0 or newer: https://github.com/garyttierney/me3

INSTALL
1. Put the folder ERSF next to your .me3 profile. me3 keeps its profiles in
   %LOCALAPPDATA%\garyttierney\me3\config\profiles on Windows and in ~/.config/me3/profiles on Linux.
2. Open the profile in a text editor and add:

   [[natives]]
   path = 'ERSF/ERSF.dll'
   load_early = true

   Paths are relative to the profile, so any other place works with the right path. load_early lets the mod start
   before the game has made its first locks.
3. UnlockTheFps, FromStutterFix and SetCPUAffinity aren't needed next to it: what they do is built in.
4. Start the game through me3.

SETTINGS
ERSF.toml appears in the folder at the first start. Every setting under [Engine] is one repair, so that you can turn
one off when you think it causes a problem. With ERPF they are also in the game's menu.

ERSF.log in the folder says what was found and replaced.

LINUX
With a Radeon RX 6000 card start the game with RADV_DEBUG=nongg, because of a bug of the driver.

Description, all settings and the source: https://github.com/TheElevatedOne/elden/tree/main/ERSF
Licenses: LICENSE.txt, and licenses/ for the Rust crates built into the DLL.
