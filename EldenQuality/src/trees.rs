//! Trees and bushes move with a wind of their own, which the game works out for each of them. The changed shaders need to
//! know how far its ten clocks went since the frame before. The game copies a tree's wind to the graphics card in one
//! piece, unused places included, so the mod leaves it there.
use std::{
    mem::transmute,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

use elden_common::{hook, log, pattern};
use elden_motion::{TREE_CLOCKS, TREE_SPARE};

use crate::{jitter, motion};

/// `SpeedTree::CWind`.
mod wind {
    /// Where what the shaders get begins.
    pub const TABLE: usize = 0x570;
    /// A gap that nothing uses, between some switches and an address.
    pub const GAP: usize = 0x69C;
}

static ORIGINALS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

type AdvanceFn = unsafe extern "system" fn(usize, u8, f32);
type FillFn = unsafe extern "system" fn(usize, usize, usize, usize, *const usize, u32);
type FillCopyFn = unsafe extern "system" fn(usize, usize, usize, *const usize, u32, usize);

pub fn follow() {
    let find = |what, pattern| pattern::find_function(what, pattern);
    let hooks = [
        (find("clocks of wind", "48 81 EC 80 00 00 00 F3 0F 10 89 10 05 00 00"), on_advance as *const () as usize),
        (find("wind of trees", "41 B8 04 00 00 00 48 69 D7 10 01 00 00 48 8B 88 E0 05 00 00"), on_fill as *const () as usize),
        (find("wind of trees, copied", "48 69 CF 10 01 00 00 4C 8D 60 30 41 B8 10 00 00 00"), on_fill_copy as *const () as usize),
    ];
    if hooks.iter().any(|(target, _)| target.is_none()) {
        return;
    }
    for ((target, detour), original) in hooks.into_iter().zip(&ORIGINALS) {
        // SAFETY: the functions the patterns belong to, with their signatures.
        if let Err(e) = unsafe { hook::function_into(target.unwrap_or_default(), detour, original) } {
            return log!("wind of trees: {e}");
        }
    }
}

/// The address of a place in the table of a wind.
fn place(wind: usize, (row, column): (u32, u32)) -> *mut f32 {
    (wind + wind::TABLE + row as usize * 16 + column as usize * 4) as *mut f32
}

/// The game moves the clocks of a wind on.
unsafe extern "system" fn on_advance(wind: usize, blows: u8, time: f32) {
    // SAFETY: a live wind; the original gets its own arguments.
    unsafe {
        let original: AdvanceFn = transmute(ORIGINALS[0].load(Relaxed));
        let before = TREE_CLOCKS.map(|c| place(wind, c).read());
        original(wind, blows, time);
        for i in 0..before.len() {
            let went = place(wind, TREE_CLOCKS[i]).read() - before[i];
            // More than that isn't a movement anyone saw.
            place(wind, TREE_SPARE[i]).write(if blows != 0 && went.abs() < 8.0 { went } else { 0.0 });
        }
        ((wind + wind::GAP) as *mut u32).write(jitter::frame());
    }
}

/// A wind that wasn't moved on since the last frame stands still.
///
/// # Safety
/// A live wind.
unsafe fn settle(wind: usize) {
    // SAFETY: as promised.
    unsafe {
        let gap = (wind + wind::GAP) as *mut u32;
        let since = gap.read();
        if since != 0 && jitter::frame().wrapping_sub(since) > 1 {
            for spare in TREE_SPARE {
                place(wind, spare).write(0.0);
            }
            gap.write(0);
        }
    }
}

/// # Safety
/// An address the game itself reads right after.
unsafe fn at(address: usize) -> usize {
    unsafe { (address as *const usize).read() }
}

unsafe extern "system" fn on_fill(this: usize, out: usize, context: usize, model: usize, trees: *const usize, count: u32) {
    // SAFETY: the same reads as in the game's function, which comes right after with its own arguments.
    unsafe {
        if motion::active() {
            for i in 0..count as usize {
                let own = at(at(trees.add(i).read() + 0x60) + 0x390);
                if own != 0 {
                    settle(own);
                }
            }
        }
        let original: FillFn = transmute(ORIGINALS[1].load(Relaxed));
        original(this, out, context, model, trees, count);
    }
}

unsafe extern "system" fn on_fill_copy(this: usize, context: usize, model: usize, trees: *const usize, count: u32, ready: usize) {
    // SAFETY: as above.
    unsafe {
        if motion::active() && at(ready + 0x60) == 0 {
            for i in 0..count as usize {
                let tree = at(trees.add(i).read() + 0x58);
                if at(tree + 0x40) == 0 && at(tree + 0x38) != 0 {
                    settle(at(tree + 0x38));
                }
            }
        }
        let original: FillCopyFn = transmute(ORIGINALS[2].load(Relaxed));
        original(this, context, model, trees, count, ready);
    }
}
