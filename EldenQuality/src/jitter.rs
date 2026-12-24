//! The camera is moved by a part of a pixel in every frame, so that antialiasing sees more than one point of each pixel. The
//! game decides by how much; whoever replaces its antialiasing has to know.
use std::{
    mem::transmute,
    sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*},
};

use elden_common::{hook, log, pattern};

use crate::characters;

/// `GXBS::GXAntiAliasingFilter`.
mod filter {
    /// Whether there is an earlier picture to go on from.
    pub const HAS_PAST: usize = 0x130;
}

static FRAME: AtomicU32 = AtomicU32::new(0);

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
        let offset = pack(*out);
        // No two frames in a row have the same one.
        if SCENE.swap(offset, Relaxed) != offset {
            FRAME.fetch_add(1, Relaxed);
            characters::next_frame();
        }
        result
    }
}

/// The game prepares its antialiasing, which is drawn right after.
#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn on_set_up(filter: usize, a: usize, b: u32, c: u32, d: usize, e: usize, f: usize, g: u8, h: usize) {
    // SAFETY: a live filter; the original gets its own arguments.
    unsafe {
        let past = *((filter + filter::HAS_PAST) as *const u8) != 0;
        NEXT.store(SCENE.load(Relaxed), Relaxed);
        if !past {
            CUT.store(true, Relaxed);
        }
        let original: SetUpFn = transmute(SET_UP.load(Relaxed));
        original(filter, a, b, c, d, e, f, g, h)
    }
}

/// For the antialiasing that is being drawn.
pub fn take() -> Option<Jitter> {
    if !FOUND.load(Relaxed) {
        return None;
    }
    let v = NEXT.load(Relaxed);
    Some(Jitter { offset: [f32::from_bits(v as u32), f32::from_bits((v >> 32) as u32)], cut: CUT.swap(false, Relaxed) })
}
