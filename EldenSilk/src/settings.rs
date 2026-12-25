//! All settings of the mod.
use elden_common::config::{Config, Setting};

pub static FAST_LOCKS: Setting = Setting::switch("Engine", "FastLocks", true)
    .text(
        "Fast locks",
        "The game asks Windows for every lock and signal, several for each object it loads. With this they live in the \
         game's own memory, which takes a fraction of the time.",
    )
    .after_restart();

pub static GPU_MEMORY: Setting = Setting::switch("Engine", "GpuMemory", true)
    .text(
        "Graphics memory",
        "Gives memory of the graphics card back without searching through all of it. It matters most with ray tracing, where \
         the search takes about a millisecond per frame.",
    )
    .after_restart();

pub static EFFECTS: Setting = Setting::switch("Engine", "Effects", true)
    .text(
        "Effects",
        "The part of the game that moves fire, spells, fog and rain was built with checks for programming mistakes, which take \
         half of its time. With this they are left out.",
    )
    .after_restart();

pub static LIGHT_SETTINGS: Setting = Setting::switch("Engine", "LightSettings", true).text(
    "Light settings",
    "The game mixes about 500 values for light, fog and colours anew in each frame, for the time of day and all places \
     around you. With this it does that only for the values that change.",
);

pub static WORLD_SHIFTS: Setting = Setting::switch("Engine", "WorldShifts", true).text(
    "World shifts",
    "Every 32 m the game moves the whole world back to its middle, which makes a frame 5 to 9 ms longer. With this it does \
     that every 128 m, and in less time.",
);

pub static CONFIG: Config = Config {
    name: "EldenSilk",
    about: "EldenSilk: makes slow parts of the game's engine fast. Every setting is one repair. Turn one off to see whether it \
            causes a problem.",
    settings: &[&FAST_LOCKS, &GPU_MEMORY, &EFFECTS, &LIGHT_SETTINGS, &WORLD_SHIFTS],
    sections: &[("Engine", "Engine", "Repairs of the engine that all parts of the game gain from")],
};

elden_common::export_settings!(crate::settings::CONFIG);
