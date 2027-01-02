//! All settings of the mod.
use elden_common::config::{Config, Preset, Setting};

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
pub static UPSCALING: Setting = Setting::choice(
    "Antialiasing",
    "Upscaling",
    0,
    &[("off", "Off"), ("quality", "Quality"), ("balanced", "Balanced"), ("performance", "Performance")],
)
.text(
    "Upscaling",
    "Draws the scene with fewer pixels, and the antialiasing fills in the rest: 44 % of the pixels with Quality, 35 % with \
     Balanced, 25 % with Performance. Menus stay as sharp as they are. Worth it above all with ray tracing.",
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
    "FSR 3.1 shows a computed picture between every two of the game's, which looks twice as smooth. It adds some input delay. \
     If it stays off, ERQL.log says why.",
);

pub static BOUNCED_LIGHT: Setting = Setting::switch("RayTracing", "BouncedLight", false).text(
    "Bounced light",
    "Things light up what is next to them, in their own colour, and corners where little light gets to are darker. Needs the \
     game's Ray Tracing Quality. If all three effects here were off, take a fast travel to see all of it.",
);

pub static REFLECTIONS: Setting = Setting::switch("RayTracing", "Reflections", false).text(
    "Reflections",
    "Water, metal, polished stone and wet ground mirror what is really around them, also what is outside of the picture. \
     Needs the game's Ray Tracing Quality.",
);

pub static RAY_SHADOWS: Setting = Setting::switch("RayTracing", "Shadows", true).text(
    "Shadows",
    "Soft shadows of the sun, also from small things: what the game's own ray tracing does, in less time. Needs the game's Ray \
     Tracing Quality.",
);

pub static SHADOW_RESOLUTION: Setting =
    Setting::choice("Shadows", "Resolution", 0, &[("auto", "Automatic"), ("game", "The game's own"), ("6144", "6144"), ("8192", "8192")]).text(
        "Shadow resolution",
        "How fine the shadows of the sun and the moon are. The game's own is 4096. 6144 needs 400 MB more video memory, 8192 \
         needs 580 MB more. Automatic is 8192, but the game's own while rays draw the edges of the shadows. Needs Shadow \
         Quality on Maximum in the game's graphics settings.",
    );

pub static CHROMATIC_ABERRATION: Setting = Setting::switch("Lens", "ChromaticAberration", false)
    .text("Chromatic aberration", "The game's coloured edges towards the sides of the picture, as from a cheap lens.");
pub static VIGNETTE: Setting =
    Setting::switch("Lens", "Vignette", false).text("Vignette", "The game's dark corners.");

pub static OBJECTS: Setting = Setting::range("Distance", "Objects", 2.0, 0.5, 4.0, 0.25).text(
    "Detail of objects",
    "How much further away objects keep their detailed model and textures. 1 is the game's own distance, less is faster.",
);
pub static DRAW_DISTANCE: Setting = Setting::range("Distance", "DrawDistance", 1.5, 0.5, 4.0, 0.25)
    .text("Draw distance", "How much further away objects are there at all. Takes full effect after the next fast travel.");
pub static GRASS: Setting =
    Setting::range("Distance", "Grass", 1.5, 0.5, 4.0, 0.25).text("Grass", "How much further away grass grows. Takes effect after the next fast travel.");
pub static SHADOW_DISTANCE: Setting = Setting::range("Distance", "Shadows", 1.5, 0.5, 4.0, 0.25)
    .text("Shadows", "How much further away objects have a shadow.");
pub static LIGHTS: Setting = Setting::range("Distance", "Lights", 2.0, 1.0, 4.0, 0.25).text(
    "Lights and effects",
    "How much further away lamps, fires and smoke are seen. Needs Lighting Quality and Effects Quality on Maximum in the \
     game's graphics settings.",
);
pub static LAND: Setting = Setting::range("Distance", "Land", 1.0, 1.0, 2.0, 0.25).text(
    "Land",
    "How much further away the land and the buildings on it are there in full detail instead of as simple models. Costs \
     processor time and memory.",
);
pub static ANIMATIONS: Setting = Setting::switch("Distance", "Animations", true).text(
    "Smooth animations",
    "The game moves only the ten most important characters in every frame, the others less often. With this all in view move \
     smoothly.",
);
pub static STEADY: Setting = Setting::switch("Distance", "Steady", true).text(
    "Steady distances",
    "The game shortens all distances when the frame rate falls, so things vanish and come back. This keeps them as they are.",
);

/// `Test.A` to `Test.W` in the test rig: numbers for trying things out while the game runs. From I on they are for the rays.
#[cfg(feature = "rig")]
static TEST: [Setting; 23] = {
    const fn knob(key: &'static str) -> Setting {
        Setting::range("Test", key, -1000.0, -1000.0, 100000.0, 0.01)
    }
    [
        knob("A"), knob("B"), knob("C"), knob("D"), knob("E"), knob("F"), knob("G"), knob("H"),
        knob("I"), knob("J"), knob("K"), knob("L"), knob("M"), knob("N"), knob("O"), knob("P"),
        knob("Q"), knob("R"), knob("S"), knob("T"), knob("U"), knob("V"), knob("W")]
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
    name: "ERQL",
    about: "ERQL (Elden Ring Quality): a better picture. Changes in this file are taken over while the game runs.",
    #[cfg(not(feature = "rig"))]
    settings: &[&METHOD, &UPSCALING, &SHARPNESS, &TEXTURE_DETAIL, &FRAME_GENERATION, &OBJECTS, &DRAW_DISTANCE, &GRASS, &SHADOW_DISTANCE, &LIGHTS, &LAND, &ANIMATIONS, &STEADY, &SHADOW_RESOLUTION, &BOUNCED_LIGHT, &REFLECTIONS, &RAY_SHADOWS, &CHROMATIC_ABERRATION, &VIGNETTE],
    #[cfg(feature = "rig")]
    settings: &[
        &METHOD,
        &UPSCALING,
        &SHARPNESS,
        &TEXTURE_DETAIL,
        &FRAME_GENERATION,
        &OBJECTS,
        &DRAW_DISTANCE,
        &GRASS,
        &SHADOW_DISTANCE,
        &LIGHTS,
        &LAND,
        &ANIMATIONS,
        &STEADY,
        &SHADOW_RESOLUTION,
        &BOUNCED_LIGHT,
        &REFLECTIONS,
        &RAY_SHADOWS,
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
        &TEST[8],
        &TEST[9],
        &TEST[10],
        &TEST[11],
        &TEST[12],
        &TEST[13],
        &TEST[14],
        &TEST[15], &TEST[16], &TEST[17], &TEST[18], &TEST[19], &TEST[20], &TEST[21], &TEST[22],
    ],
    sections: &[
        ("Antialiasing", "Antialiasing", "FSR in place of the game's antialiasing, at full resolution or with fewer pixels"),
        ("FrameGeneration", "Frame generation", "Twice as many pictures per second, half of them computed"),
        ("Distance", "Distance", "How far away things are drawn, and with how much detail"),
        ("Shadows", "Shadows", "How fine shadows are"),
        ("RayTracing", "Ray tracing", "Light, reflections and shadows from rays. Needs the game's Ray Tracing Quality at any level"),
        ("Lens", "Lens", "What the game adds to look like a film camera"),
    ],
    presets: &[
        Preset {
            name: "Original",
            help: "The picture as the game makes it by itself.",
            values: &[
                (&METHOD, GAME as f64),
                (&TEXTURE_DETAIL, 0.0),
                (&OBJECTS, 1.0),
                (&DRAW_DISTANCE, 1.0),
                (&GRASS, 1.0),
                (&SHADOW_DISTANCE, 1.0),
                (&LIGHTS, 1.0),
                (&LAND, 1.0),
                (&ANIMATIONS, 0.0),
                (&STEADY, 0.0),
                (&SHADOW_RESOLUTION, 1.0),
                (&RAY_SHADOWS, 0.0),
                (&CHROMATIC_ABERRATION, 1.0),
                (&VIGNETTE, 1.0),
            ],
        },
        Preset {
            name: "Fast",
            help: "For older graphics cards: fewer pixels with FSR 3.1, and grass, shadows and detail end sooner than in the game.",
            values: &[
                (&METHOD, FSR3 as f64),
                (&UPSCALING, 1.0),
                (&OBJECTS, 0.75),
                (&DRAW_DISTANCE, 1.0),
                (&GRASS, 0.5),
                (&SHADOW_DISTANCE, 0.75),
                (&LIGHTS, 1.0),
                (&LAND, 1.0),
                (&ANIMATIONS, 0.0),
                (&STEADY, 0.0),
                (&SHADOW_RESOLUTION, 1.0),
                (&RAY_SHADOWS, 0.0),
            ],
        },
        Preset { name: "Enhanced", help: "FSR, everything is visible from further away, and finer shadows. The default.", values: &[] },
        Preset {
            name: "Ray traced",
            help: "Bounced light, reflections and shadows from rays. Needs the game's Ray Tracing Quality on any level.",
            values: &[(&BOUNCED_LIGHT, 1.0), (&REFLECTIONS, 1.0)],
        },
    ],
};

elden_common::export_settings!(crate::settings::CONFIG);
