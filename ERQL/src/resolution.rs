//! The scene drawn with fewer pixels than the picture has.
//!
//! The engine can do that and lets its antialiasing bring the scene up to the full size, but the PC version never asks for
//! it. One thing about it was left unfinished: what is drawn into the picture after the antialiasing still gets the measures
//! of the smaller scene, although it is drawn in the full size.
use std::{
    ffi::c_void,
    mem::transmute,
    sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed},
};

use elden_common::{hook, log, pattern, rtti};
use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::Direct3D12::{D3D12_VIEWPORT, ID3D12GraphicsCommandList},
    },
    core::Interface,
};

use crate::{
    antialiasing, rays,
    settings::{UPSCALING, test},
};

/// Parts of the width and the height, as AMD recommends them.
const SHARES: [f32; 4] = [1.0, 1.0 / 1.5, 1.0 / 1.7, 1.0 / 2.0];

/// `GXSR::GXRenderContext`, what the steps of a frame are drawn with. Each thread has its own.
mod context {
    pub const DRAWING: usize = 0x550;
    /// The four shares, then which one counts: that before the antialiasing, that after it, or none.
    pub const SHARES: usize = 0x78c;
    pub const COUNTS: usize = 0x79c;
    /// In its camera: width and height of the whole, twice those of the part, how much of the whole that is, the share.
    pub const SIZES: usize = 0x850;
}

/// What the engine knows about the list that it records.
mod drawing {
    pub const LIST: usize = 0x8;
    /// Left, top, width, height, nearest and farthest depth.
    pub const VIEW: usize = 0xcc;
    /// Left, top, right, bottom.
    pub const EDGES: usize = 0x190;
}

/// The steps of a frame are in groups. This one has the scene from its first to its last step.
const SCENE: u32 = 0x38;

/// Steps after the antialiasing that get everything in the full size: sparks and glowing things, then the glow of the whole
/// picture and its tones. The blur of what is out of focus, in between, has its own ways to deal with a smaller scene.
fn is_whole(step: u32) -> bool {
    (0x3b..=0x3d).contains(&step) || (0x40..0x7f).contains(&step)
}

/// `GXBS::GXMotionBlurFilter`, which draws in that step in between.
mod blur {
    pub const CLASS: &str = "GXBS::GXMotionBlurFilter";
    /// Place of the function that draws in the function table.
    pub const DRAW: usize = 1;
    /// Of the four things it can draw: the blur of everything that moves. The others come before the antialiasing.
    pub const MOVING: u64 = 0;
}

/// Before the antialiasing and after it, then the same for the last frame.
type Shares = [f32; 4];
type SetFn = unsafe extern "system" fn(usize, *const Shares);
type StepFn = unsafe extern "system" fn(usize, usize, *mut u32, u32, u8);
/// The filter, the context, then what to draw with and which of its four things it is.
type BlurFn = unsafe extern "system" fn(usize, usize, *const [u64; 2]);

const ONE: u32 = 1.0f32.to_bits();
static SHARE: AtomicU32 = AtomicU32::new(ONE);
/// Whether the antialiasing is one that can fill in what is missing.
static POSSIBLE: AtomicBool = AtomicBool::new(false);
/// Something went wrong, so the scene keeps the full size until the game is started again.
static GIVEN_UP: AtomicBool = AtomicBool::new(false);
static ORIGINALS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static BLUR: AtomicUsize = AtomicUsize::new(0);

pub fn follow() {
    antialiasing::tell_if_late();
    let set = pattern::find_function("resolution", "48 83 EC 28 F3 0F 10 91 04 0F 00 00 0F 10 02 0F 28 CA 0F 11 81 DC 0E 00 00");
    let step = pattern::find_function("steps", "41 81 E1 00 00 FF FF 49 8B D8 80 7C 24 50 00 48 8B F2 44 89 4C 24 48 75 40 45 39 08 74 3B");
    let (Some(set), Some(step)) = (set, step) else { return };
    // SAFETY: the functions the patterns belong to, with their signatures.
    unsafe {
        for (i, (target, detour)) in [(step, on_step as *const () as usize), (set, on_set as *const () as usize)].into_iter().enumerate() {
            if let Err(e) = hook::function_into(target, detour, &ORIGINALS[i]) {
                return log!("upscaling: {e}");
            }
        }
        let Some(table) = rtti::vtable(blur::CLASS) else { return log!("upscaling: motion blur goes on as it is") };
        BLUR.store(*(table as *const usize).add(blur::DRAW), Relaxed);
        hook::table_entry(table, blur::DRAW, on_blur as *const () as usize);
    }
}

/// How much of the width and height the scene is drawn with in this frame.
pub fn share() -> f32 {
    f32::from_bits(SHARE.load(Relaxed))
}

pub fn wanted() -> f32 {
    if GIVEN_UP.load(Relaxed) { 1.0 } else { SHARES[UPSCALING.index()] }
}

/// A smaller scene without everything that belongs to it would leave a second, smaller picture in the corner.
pub fn give_up(reason: &str) {
    if !GIVEN_UP.swap(true, Relaxed) {
        log!("upscaling is switched off: {reason}");
    }
}

fn sized(whole: [u32; 2], share: f32) -> [u32; 2] {
    // The engine goes in steps of four pixels.
    if share == 1.0 { whole } else { whole.map(|s| ((s / 4) as f32 * share + 0.5) as u32 * 4) }
}

/// The part of a picture of this size that the scene of this frame takes up, from its top left corner.
pub fn part(whole: [u32; 2]) -> [u32; 2] {
    sized(whole, share())
}

/// What `part` will be once the setting has got through to the game.
pub fn wanted_part(whole: [u32; 2]) -> [u32; 2] {
    sized(whole, wanted())
}

/// The camera is moved by this much in the frame that begins. It stays in place if nothing blends the frames.
pub fn camera_moves(offset: [f32; 2]) {
    POSSIBLE.store(offset != [0.0; 2], Relaxed);
}

/// The engine sets the shares of the frame that begins.
unsafe extern "system" fn on_set(object: usize, shares: *const Shares) {
    let before = share();
    #[cfg(feature = "rig")]
    crate::order::note("set shares");
    let now = if POSSIBLE.load(Relaxed) && (antialiasing::seen() || test(3, 0.0) == 5.0) { wanted() } else { 1.0 };
    SHARE.store(now.to_bits(), Relaxed);
    let own = [now, 1.0, before, 1.0];
    // SAFETY: the original with its own object. Its shares only change if they are asked to.
    unsafe {
        let original: SetFn = transmute(ORIGINALS[1].load(Relaxed));
        original(object, if now == 1.0 && before == 1.0 { shares } else { &own })
    }
}

/// A thread comes to a command, whose key says which step it belongs to. If that is another one than before, the state that was
/// set up for the step is taken over. `last` is the key before, and 16 bytes behind it which state that was.
unsafe extern "system" fn on_step(steps: usize, context: usize, last: *mut u32, key: u32, sets_up: u8) {
    // SAFETY: the original with its own arguments; the context is only used by this thread.
    unsafe {
        let before = last.read();
        let original: StepFn = transmute(ORIGINALS[0].load(Relaxed));
        original(steps, context, last, key, sets_up);
        let now = last.read();
        if now != before && now >> 23 & 0x3f == SCENE {
            rays::see_camera(context);
        }
        if now != before && share() != 1.0 && now >> 23 & 0x3f == SCENE && is_whole(now >> 16 & 0x7f) {
            make_whole(context);
            // The next step starts from its own state again, even if that is the same.
            last.cast::<usize>().add(2).write(0);
        }
    }
}

/// The blur looks up depth and motion in the part that the scene was drawn into. By now both fill the whole picture (see
/// `antialiasing::spread`), so it would take what moves in the top left for the whole: everything would be blurred but a large
/// shadow of the player, next to the player.
unsafe extern "system" fn on_blur(filter: usize, context: usize, what: *const [u64; 2]) {
    // SAFETY: the original with its own arguments; the context is only used by this thread.
    unsafe {
        let original: BlurFn = transmute(BLUR.load(Relaxed));
        if share() == 1.0 || (*what)[1] != blur::MOVING || test(3, 0.0) == 6.0 {
            return original(filter, context, what);
        }
        let shares = (context + context::SHARES) as *mut Shares;
        let before = shares.replace([1.0; 4]);
        original(filter, context, what);
        // What follows in this step still goes by the smaller scene.
        shares.write(before);
    }
}

/// From here on the scene has the size of the picture.
unsafe fn make_whole(context: usize) {
    // SAFETY: the caller's context, which has all of this.
    unsafe {
        let sizes = (context + context::SIZES) as *mut [u32; 9];
        let [width, height, part_width, part_height, ..] = *sizes;
        *sizes = [width, height, width, height, width, height, ONE, ONE, ONE];
        *((context + context::SHARES) as *mut Shares) = [1.0; 4];
        *((context + context::COUNTS) as *mut u32) = 2;

        let drawing = *((context + context::DRAWING) as *const usize);
        let view = (drawing + drawing::VIEW) as *mut D3D12_VIEWPORT;
        if [(*view).Width, (*view).Height] != [part_width as f32, part_height as f32] {
            return;
        }
        let edges = (drawing + drawing::EDGES) as *mut RECT;
        ((*view).Width, (*view).Height) = (width as f32, height as f32);
        *edges = RECT { left: 0, top: 0, right: width as i32, bottom: height as i32 };
        let list = **((drawing + drawing::LIST) as *const *const *mut c_void);
        if let Some(list) = ID3D12GraphicsCommandList::from_raw_borrowed(&list) {
            list.RSSetViewports(&[*view]);
            list.RSSetScissorRects(&[*edges]);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sizes() {
        let sized = |share| super::sized([1920, 1080], super::SHARES[share]);
        assert_eq!([sized(0), sized(1), sized(2), sized(3)], [[1920, 1080], [1280, 720], [1128, 636], [960, 540]]);
    }
}
