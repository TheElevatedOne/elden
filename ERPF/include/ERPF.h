/*
 * ERPF mod API.
 *
 * ERPF shows the config file of every loaded mod in the game's own settings menu. A mod
 * needs nothing to appear there: a `<dll name>.toml` or `<dll name>.ini` next to the DLL is enough,
 * and changes to it take effect after a restart.
 *
 * To apply changes without a restart, export ERPF_OnConfigChanged from your DLL. There is
 * nothing to link and no load order to respect: ERPF looks the exports up by name with
 * GetProcAddress, and a mod that exports them works the same when ERPF isn't installed.
 */
#ifndef ERPF_H
#define ERPF_H

#ifdef __cplusplus
#define ERPF_EXPORT extern "C" __declspec(dllexport)
#else
#define ERPF_EXPORT __declspec(dllexport)
#endif

/*
 * Called after ERPF has written one changed option to your config file, once per option.
 *
 * Runs on an ERPF thread, not on the game's main thread: hand the change over to your
 * code the way you would from any other thread. Calls never overlap. All strings are UTF-8 and
 * valid only during the call.
 *
 *   config_path  full path of the config file that changed
 *   section      INI section or TOML table ("Lod", "Lod.Grass"); "" for keys outside any
 *   key          the option's key
 *   value        the new value as text: true, false, 12, 1.5, a string without its quotes,
 *                or [1.0, 0.5, 0.0] for an array of numbers
 *
 * Re-reading the whole file is a fine way to handle it.
 *
 * Return nonzero if the change has taken effect, 0 if it needs a game restart.
 */
ERPF_EXPORT int ERPF_OnConfigChanged(const char *config_path, const char *section,
                                                      const char *key, const char *value);

/*
 * Optional. Describes your options: names, ranges, choices, and which ones need a restart. A
 * null-terminated UTF-8 TOML document that stays valid while the game runs (a string literal).
 * The format is in the ERPF README, under "Schema".
 */
ERPF_EXPORT const char *ERPF_Schema(void);

#endif
