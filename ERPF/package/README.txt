ERPF @VERSION@ - Elden Ring Preferences
The settings of your DLL mods in the game's own menu: System > Game Options > Mod Options.

Offline only: play with Easy Anti-Cheat switched off, like with any other DLL mod.

NEEDS
- Elden Ring 1.17.2 (eldenring.exe 2.7.2.0)
- Mod Engine 3 (me3): https://github.com/garyttierney/me3
- ERNativeUI 1.3.0 or newer: https://www.nexusmods.com/eldenring/mods/10767

INSTALL
1. Put the folder ERPF next to your .me3 profile. me3 keeps its profiles in
   %LOCALAPPDATA%\garyttierney\me3\config\profiles on Windows and in ~/.config/me3/profiles on Linux.
2. Open the profile in a text editor and add ERPF as the last of the [[natives]], after ERNativeUI:

   [[natives]]
   path = 'ERPF/ERPF.dll'

   Paths are relative to the profile, so any other place works with the right path.
3. Start the game through me3 and open System > Game Options > Mod Options.

ERPF.log in the folder says which mods and settings files were found. To leave a mod out, write the name of its DLL
into a file ERPF.txt in the folder, one per line.

Description, the API for mod authors and the source: https://github.com/TheElevatedOne/elden/tree/main/ERPF
Licenses: LICENSE.txt, and licenses/ for the Rust crates built into the DLL.
