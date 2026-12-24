//! All settings of the mod.
use elden_common::config::{Config, Setting};

/// What smooths the edges.
pub const FSR4: usize = 0;
pub const FSR3: usize = 1;
pub const GAME: usize = 2;

pub static METHOD: Setting = Setting::choice(
    "Antialiasing",
    "Method",
    FSR4,
    &[("fsr4", "FSR 4.1"), ("fsr3", "FSR 3.1"), ("game", "The game's own")],
)
.text(
    "Antialiasing",
    "What smooths edges and flicker. FSR 4.1 gives the clearest picture in motion. FSR 3.1 costs less. Needs Antialiasing \
     Quality on High in the game's graphics settings.",
);
pub static SHARPNESS: Setting = Setting::range("Antialiasing", "Sharpness", 0.5, 0.0, 1.0, 0.05)
    .text("Sharpness", "Sharpens the picture after FSR. 0 leaves it as it is, 0.5 is about as sharp as the game.");

pub static TEXTURE_DETAIL: Setting = Setting::range("Antialiasing", "TextureDetail", 1.0, 0.0, 2.0, 0.1).text(
    "Texture detail",
    "How much finer textures are drawn with FSR, which would smooth some of their detail away otherwise. Too much makes them \
     flicker.",
);

pub static FRAME_GENERATION: Setting = Setting::switch("FrameGeneration", "Enabled", false).text(
    "Frame generation",
    "FSR 3.1 shows a computed picture between every two of the game's, which looks twice as smooth. It adds some input delay.",
);

pub static CHROMATIC_ABERRATION: Setting = Setting::switch("Lens", "ChromaticAberration", false)
    .text("Chromatic aberration", "The game's coloured edges towards the sides of the picture, as from a cheap lens.");
pub static VIGNETTE: Setting =
    Setting::switch("Lens", "Vignette", false).text("Vignette", "The game's dark corners.");

/// `Test.A` to `Test.H` in the test rig: numbers for trying things out while the game runs.
#[cfg(feature = "rig")]
static TEST: [Setting; 8] = {
    const fn knob(key: &'static str) -> Setting {
        Setting::range("Test", key, -1000.0, -1000.0, 100000.0, 0.01)
    }
    [knob("A"), knob("B"), knob("C"), knob("D"), knob("E"), knob("F"), knob("G"), knob("H")]
};

/// A number to try out, or the given one if there is none.
#[allow(dead_code)]
pub fn test(_knob: usize, value: f32) -> f32 {
    #[cfg(feature = "rig")]
    if TEST[_knob].get() > -999.0 {
        return TEST[_knob].get();
    }
    value
}

pub static CONFIG: Config = Config {
    name: "EldenQuality",
    about: "EldenQuality: a better picture. Changes in this file are taken over while the game runs.",
    #[cfg(not(feature = "rig"))]
    settings: &[&METHOD, &SHARPNESS, &TEXTURE_DETAIL, &FRAME_GENERATION, &CHROMATIC_ABERRATION, &VIGNETTE],
    #[cfg(feature = "rig")]
    settings: &[
        &METHOD,
        &SHARPNESS,
        &TEXTURE_DETAIL,
        &FRAME_GENERATION,
        &CHROMATIC_ABERRATION,
        &VIGNETTE,
        &TEST[0],
        &TEST[1],
        &TEST[2],
        &TEST[3],
        &TEST[4],
        &TEST[5],
        &TEST[6],
        &TEST[7],
    ],
    sections: &[
        ("Antialiasing", "Antialiasing", "FSR in place of the game's antialiasing, at full resolution"),
        ("FrameGeneration", "Frame generation", "Twice as many pictures per second, half of them computed"),
        ("Lens", "Lens", "What the game adds to look like a film camera"),
    ],
};

elden_common::export_settings!(crate::settings::CONFIG);
