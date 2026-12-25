//! The camera is moved by a part of a pixel in every frame, so that antialiasing sees more than one point of each pixel. The
//! game decides by how much; whoever replaces its antialiasing has to know.
use std::{
    mem::transmute,
    sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*},
};

use elden_common::{hook, log, pattern};

use crate::{characters, gpu, resolution};

/// `GXBS::GXAntiAliasingFilter`.
mod filter {
    /// Whether there is an earlier picture to go on from.
    pub const HAS_PAST: usize = 0x130;
}

static FRAME: AtomicU32 = AtomicU32::new(0);

/// The frame that was counted last, as the card's side counts them.
static COUNTED: AtomicU64 = AtomicU64::new(u64::MAX);
/// The offset in pixels that the scene is drawn with, and the one that belongs to the antialiasing that comes next.
static SCENE: AtomicU64 = AtomicU64::new(0);
static NEXT: AtomicU64 = AtomicU64::new(0);
static CUT: AtomicBool = AtomicBool::new(true);
static FOUND: AtomicBool = AtomicBool::new(false);
static OFFSET: AtomicUsize = AtomicUsize::new(0);
static SET_UP: AtomicUsize = AtomicUsize::new(0);

pub struct Jitter {
    /// To the right and down, in pixels.
    pub offset: [f32; 2],
    /// The camera jumped: nothing of the earlier pictures may be used.
    pub cut: bool,
}

type OffsetFn = unsafe extern "system" fn(usize, *mut [f32; 2]) -> *mut [f32; 2];
type SetUpFn = unsafe extern "system" fn(usize, usize, u32, u32, usize, usize, usize, u8, usize);

fn pack(v: [f32; 2]) -> u64 {
    v[0].to_bits() as u64 | (v[1].to_bits() as u64) << 32
}

/// The Halton sequence: numbers from 0 to 1 that fill the space between them evenly.
fn spread(mut index: u32, base: u32) -> f32 {
    let (mut result, mut part) = (0.0, 1.0);
    while index > 0 {
        part /= base as f32;
        result += part * (index % base) as f32;
        index /= base;
    }
    result
}

/// Counts the frames that the game draws, from the moment when it begins one.
pub fn frame() -> u32 {
    FRAME.load(Relaxed)
}

pub fn follow() {
    let offset = pattern::find_function("camera offset", "8B B9 24 01 00 00 0F 29 74 24 40 0F 29 7C 24 30 74 02 D1 EF");
    let set_up = pattern::find_function("antialiasing", "FF 83 24 01 00 00 8B 4B 64 80 7B 10 00 74 02 03 C9 8B 83 24 01 00 00 3B C1");
    let (Some(offset), Some(set_up)) = (offset, set_up) else { return };
    // SAFETY: the functions the patterns belong to, with their signatures.
    unsafe {
        let hooks = [(offset, on_offset as *const () as usize, &OFFSET), (set_up, on_set_up as *const () as usize, &SET_UP)];
        for (target, detour, original) in hooks {
            match hook::function_into(target, detour, original) {
                Ok(()) => {}
                Err(e) => return log!("antialiasing: {e}"),
            }
        }
    }
    FOUND.store(true, Relaxed);
}

/// Before the scene is drawn: the game asks its filter for this frame's offset.
unsafe extern "system" fn on_offset(filter: usize, out: *mut [f32; 2]) -> *mut [f32; 2] {
    // SAFETY: the original, with its own arguments, fills `out`.
    unsafe {
        let original: OffsetFn = transmute(OFFSET.load(Relaxed));
        let result = original(filter, out);
        resolution::camera_moves(*out);
        #[cfg(feature = "rig")]
        crate::order::note("camera offset");
        let now = gpu::FRAME.load(Relaxed);
        if COUNTED.swap(now, Relaxed) != now {
            FRAME.fetch_add(1, Relaxed);
            characters::next_frame();
        }
        let share = resolution::share();
        if share != 1.0 && *out != [0.0; 2] {
            // The game has eight, enough to see every part of a pixel. If a pixel has to do for more than one in the picture,
            // that takes more.
            let all = (8.0 / (share * share)).ceil() as u32;
            let index = FRAME.load(Relaxed) % all + 1;
            *out = [2, 3].map(|base| spread(index, base) - 0.5);
        }
        SCENE.store(pack(*out), Relaxed);
        result
    }
}

/// The game prepares its antialiasing, which is drawn right after.
#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn on_set_up(filter: usize, a: usize, b: u32, c: u32, d: usize, e: usize, f: usize, g: u8, h: usize) {
    // SAFETY: a live filter; the original gets its own arguments.
    unsafe {
        #[cfg(feature = "rig")]
        crate::order::note("set up antialiasing");
        let past = *((filter + filter::HAS_PAST) as *const u8) != 0;
        NEXT.store(SCENE.load(Relaxed), Relaxed);
        if !past {
            CUT.store(true, Relaxed);
        }
        let original: SetUpFn = transmute(SET_UP.load(Relaxed));
        original(filter, a, b, c, d, e, f, g, h)
    }
}

/// The offset that the scene of the frame being drawn has.
pub fn offset() -> [f32; 2] {
    let v = NEXT.load(Relaxed);
    [f32::from_bits(v as u32), f32::from_bits((v >> 32) as u32)]
}

/// For the antialiasing that is being drawn.
pub fn take() -> Option<Jitter> {
    if !FOUND.load(Relaxed) {
        return None;
    }
    Some(Jitter { offset: offset(), cut: CUT.swap(false, Relaxed) })
}
