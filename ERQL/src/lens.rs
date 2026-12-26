//! Two flaws of real lenses that the game paints into the picture: coloured edges and dark corners. Both are numbers it
//! hands to its last step, so without them that step has less to do.
use std::{
    mem::transmute,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

use elden_common::{hook, log, pattern};

use crate::settings::{CHROMATIC_ABERRATION, VIGNETTE};

/// What the step gets to know, made anew for every frame.
mod look {
    /// Whether the edges are coloured at all.
    pub const FRINGES: usize = 0xA8;
    /// How dark the corners get, and how wide the way there is.
    pub const DARKNESS: usize = 0xD8;
    pub const SOFTNESS: usize = 0xDC;
}

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

type ToneMapFn = unsafe extern "system" fn(usize, usize, usize, usize);

pub fn follow() {
    let Some(target) = pattern::find_function("tone mapping", "41 80 79 54 00 49 8B F1 49 89 5B D8") else { return };
    // SAFETY: the function the pattern belongs to, with its signature.
    if let Err(e) = unsafe { hook::function_into(target, on_tone_map as *const () as usize, &ORIGINAL) } {
        log!("lens: {e}");
    }
}

unsafe extern "system" fn on_tone_map(this: usize, list: usize, targets: usize, look: usize) {
    // SAFETY: the game reads the same places in the original, which gets its own arguments.
    unsafe {
        if !CHROMATIC_ABERRATION.on() {
            ((look + look::FRINGES) as *mut u8).write(0);
        }
        if !VIGNETTE.on() {
            ((look + look::DARKNESS) as *mut f32).write(0.0);
            ((look + look::SOFTNESS) as *mut f32).write(1.0);
        }
        let original: ToneMapFn = transmute(ORIGINAL.load(Relaxed));
        original(this, list, targets, look);
    }
}
