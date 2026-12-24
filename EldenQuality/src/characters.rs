//! Where the bones of characters, animals and other moving things were in the frame before. The game keeps them only for
//! the player. Here it is made to keep them for everything, and whatever moved gets a copy of its old bones in a buffer
//! that the changed shaders read (see the crate `elden-motion`).
use std::{
    mem::transmute,
    sync::{
        OnceLock,
        atomic::{AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering::*},
    },
};

use elden_common::{hook, log, pattern};
use elden_motion::{INSTANCE_ROW, MARK};
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::DXGI_SAMPLE_DESC};

use crate::{jitter, motion};

/// The game's object for the bones of one thing.
mod bones {
    /// One or two addresses: the bones now and in the frame before, taking turns.
    pub const SETS: usize = 0;
    /// Which one is now, and how many there are.
    pub const CURRENT: usize = 0x30;
    pub const SET_COUNT: usize = 0x34;
    pub const COUNT: usize = 0x38;
    /// Not 0 while there is no frame before, such as after a jump to another place.
    pub const NEW: usize = 0x3E;
    /// Unused, because an address comes next.
    pub const GAP: usize = 0x3F;
}

/// A bone is a matrix with three rows.
const BONE: usize = 48;
/// Room for the bones of a frame, for as many frames as the card can be behind.
const PER_FRAME: u32 = 80_000;
const FRAMES: u32 = 4;
/// Farther than this in one frame is a jump, not a movement.
const JUMP: f32 = 10.0;
/// The kind of drawing in which the game writes down motion itself.
const GAME_MOTION: u32 = 4;

struct Buffer {
    _resource: ID3D12Resource,
    data: usize,
    address: u64,
}

// SAFETY: the resource stays for good; writes go to places that only one thread has.
unsafe impl Send for Buffer {}
unsafe impl Sync for Buffer {}

static BUFFER: OnceLock<Option<Buffer>> = OnceLock::new();
/// How much of this frame's part is in use.
static USED: AtomicU32 = AtomicU32::new(1);
static ORIGINALS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

/// Two marks for each thread. Rust's own way of keeping something for a thread takes a lock here every time, and this is
/// asked thousands of times per frame.
mod thread {
    use super::*;
    use windows::Win32::System::Threading::{TLS_OUT_OF_INDEXES, TlsAlloc, TlsGetValue, TlsSetValue};

    /// The thread records the drawing of surfaces.
    pub const SURFACES: usize = 1;
    /// Something in the current draw has moved.
    pub const MOVING: usize = 2;
    static SLOT: AtomicU32 = AtomicU32::new(TLS_OUT_OF_INDEXES);

    pub fn start() {
        if SLOT.load(Relaxed) == TLS_OUT_OF_INDEXES {
            // SAFETY: a plain call.
            SLOT.store(unsafe { TlsAlloc() }, Relaxed);
        }
    }

    #[inline]
    pub fn marks() -> usize {
        // SAFETY: a plain call; an invalid slot gives 0.
        unsafe { TlsGetValue(SLOT.load(Relaxed)) as usize }
    }

    #[inline]
    pub fn set(before: usize, now: usize) {
        if now != before {
            // SAFETY: a number, not an address.
            let _ = unsafe { TlsSetValue(SLOT.load(Relaxed), Some(now as *const _)) };
        }
    }
}

pub fn set_surfaces(on: bool) {
    let marks = thread::marks();
    thread::set(marks, if on { marks | thread::SURFACES } else { marks & !thread::SURFACES });
}

/// Whether something in what this thread is drawing has moved.
#[inline]
pub fn moving() -> bool {
    thread::marks() & thread::MOVING != 0
}

/// Where the old bones of the things are that moved in this frame. A place is only taken, never given back, until the next
/// frame begins.
struct Places([(AtomicUsize, AtomicU64); 4096]);

static PLACES: Places = Places([const { (AtomicUsize::new(0), AtomicU64::new(0)) }; 4096]);
/// Things whose motion the game wrote down itself, and when.
static TOLD: [(AtomicUsize, AtomicU32); 512] = [const { (AtomicUsize::new(0), AtomicU32::new(0)) }; 512];

fn scattered(at: usize) -> usize {
    (at >> 4).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40
}

impl Places {
    fn row(&self, at: usize) -> impl Iterator<Item = &(AtomicUsize, AtomicU64)> {
        let first = scattered(at);
        (0..32).map(move |i| &self.0[(first + i) % self.0.len()])
    }

    fn put(&self, at: usize, frame: u32, place: u32) {
        let mark = (frame as u64) << 32;
        for (thing, value) in self.row(at) {
            let old = value.load(Relaxed);
            if old & !0xFFFF_FFFF != mark && value.compare_exchange(old, mark, Acquire, Relaxed).is_ok() {
                thing.store(at, Relaxed);
                value.store(mark | place as u64, Release);
                return;
            }
        }
    }

    fn find(&self, at: usize, frame: u32) -> u32 {
        for (thing, value) in self.row(at) {
            let value = value.load(Acquire);
            if (value >> 32) as u32 != frame {
                break;
            }
            if value as u32 != 0 && thing.load(Relaxed) == at {
                return value as u32;
            }
        }
        0
    }
}

fn told(at: usize, frame: u32) -> bool {
    let first = scattered(at);
    (0..8).map(|i| &TOLD[(first + i) % TOLD.len()]).any(|(t, f)| t.load(Relaxed) == at && frame.wrapping_sub(f.load(Relaxed)) <= 2)
}

fn tell(at: usize, frame: u32) {
    let first = scattered(at);
    for (thing, when) in (0..8).map(|i| &TOLD[(first + i) % TOLD.len()]) {
        if thing.load(Relaxed) == at || frame.wrapping_sub(when.load(Relaxed)) > 2 {
            when.store(frame, Relaxed);
            thing.store(at, Relaxed);
            return;
        }
    }
}

/// Where the changed shaders find the old bones, 0 if there is no buffer.
pub fn address() -> u64 {
    BUFFER.get().and_then(Option::as_ref).map_or(0, |b| b.address)
}

/// Once the game has a device.
pub fn start(device: &ID3D12Device) {
    thread::start();
    BUFFER.get_or_init(|| {
        let make = || {
            let mut resource: Option<ID3D12Resource> = None;
            let mut data = std::ptr::null_mut();
            // SAFETY: a complete description; memory of this kind stays readable for the card while it is mapped.
            unsafe {
                device.CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                        Width: (PER_FRAME * FRAMES) as u64 * BONE as u64,
                        Height: 1,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                        ..Default::default()
                    },
                    D3D12_RESOURCE_STATE_GENERIC_READ,
                    None,
                    &mut resource,
                )?;
                let resource = resource.ok_or_else(windows::core::Error::empty)?;
                resource.Map(0, None, Some(&mut data))?;
                let address = resource.GetGPUVirtualAddress();
                windows::core::Result::Ok(Buffer { _resource: resource, data: data as usize, address })
            }
        };
        make().inspect_err(|e| log!("no room for old bones: {e}")).ok()
    });
}

pub fn follow() {
    let find = |what, pattern| pattern::find_function(what, pattern);
    let hooks = [
        (find("room for bones", "0F 95 C1 FF C1 89 4F 34 8B 42 1C 89 47 38 89 5F 30 C6 47 3E 02"), on_make_room as *const () as usize),
        (find("data of a thing", "49 8B 81 28 01 00 00 4D 89 7B C0 4D 8B 79 58"), on_thing as *const () as usize),
        (find("drawing of things", "8B B5 A0 0B 00 00 4C 8B A5 A8 0B 00 00 4C 89 65 F0"), on_draw as *const () as usize),
    ];
    if hooks.iter().any(|(target, _)| target.is_none()) {
        return;
    }
    for ((target, detour), original) in hooks.into_iter().zip(&ORIGINALS) {
        // SAFETY: the functions the patterns belong to, with their signatures.
        if let Err(e) = unsafe { hook::function_into(target.unwrap_or_default(), detour, original) } {
            return log!("motion of characters: {e}");
        }
    }
}

/// A new frame begins.
pub fn next_frame() {
    USED.store(1, Relaxed);
}

macro_rules! original {
    ($slot:expr, ($($type:ty),*) -> $result:ty, ($($arg:expr),*)) => {{
        // SAFETY: filled with the function of this signature before the detour went in.
        let f: unsafe extern "system" fn($($type),*) -> $result = unsafe { transmute(ORIGINALS[$slot].load(Relaxed)) };
        unsafe { f($($arg),*) }
    }};
}

/// The game makes room for the bones of a thing. `past`: twice, for this frame and the one before.
unsafe extern "system" fn on_make_room(bones: usize, model: usize, _past: u8) -> u64 {
    original!(0, (usize, usize, u8) -> u64, (bones, model, 1))
}

/// # Safety
/// A live object of the game's for bones.
unsafe fn copy_past(at: usize, set: i32, count: u32, frame: u32) -> u32 {
    // SAFETY: the game reads the same addresses in the same way.
    unsafe {
        let sets = ((at + bones::SET_COUNT) as *const i32).read();
        if sets != 2 || !(0..2).contains(&set) || ((at + bones::NEW) as *const u8).read() != 0 || count == 0 {
            return 0;
        }
        let address = |i: i32| ((at + bones::SETS + i as usize * 8) as *const usize).read();
        let (now, before) = (address(set), address(1 - set));
        if now == 0 || before == 0 {
            return 0;
        }
        let size = count as usize * BONE;
        let whole = |a: usize| std::slice::from_raw_parts(a as *const u64, size / 8);
        if whole(now) == whole(before) {
            return 0;
        }
        let place = |a: usize| [12, 28, 44].map(|o| ((a + o) as *const f32).read());
        let far = place(now).iter().zip(place(before)).any(|(a, b)| !((a - b).abs() < JUMP));
        let Some(Some(buffer)) = BUFFER.get().filter(|_| !far) else { return 0 };
        let first = USED.fetch_add(count, Relaxed);
        if first + count > PER_FRAME {
            return 0;
        }
        let first = frame % FRAMES * PER_FRAME + first;
        std::ptr::copy_nonoverlapping(before as *const u8, (buffer.data + first as usize * BONE) as *mut u8, size);
        first
    }
}

/// The number of a thing's first old bone, 0 if it didn't move or the game tells its motion itself.
///
/// # Safety
/// A live object of the game's for bones.
unsafe fn past(at: usize) -> u32 {
    let frame = jitter::frame();
    // SAFETY: as promised; the last place is a gap in the object that nothing uses.
    let (set, mark) = unsafe { (((at + bones::CURRENT) as *const i32).read(), &*((at + bones::GAP) as *const AtomicU8)) };
    // What the gap holds: when the thing was drawn last (6 bits), whether it had moved, and which set of bones it had. So
    // the many things that never move are done with after one look.
    let (now, set_bit) = ((frame as u8) << 2, set as u8 & 1);
    let seen = mark.load(Acquire);
    if seen & !3 == now && seen & 1 == set_bit {
        return if seen & 2 == 0 { 0 } else { PLACES.find(at, frame) };
    }
    // Bones that weren't changed since the last frame are where they were.
    let changed = seen & !3 == now.wrapping_sub(4) && seen & 1 != set_bit;
    let place = if changed && !told(at, frame) {
        // SAFETY: as promised.
        unsafe { copy_past(at, set, ((at + bones::COUNT) as *const u32).read(), frame) }
    } else {
        0
    };
    if place != 0 {
        PLACES.put(at, frame, place);
    }
    mark.store(now | u8::from(place != 0) << 1 | set_bit, Release);
    place
}

/// The game writes down what the shaders need to know about a thing.
#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn on_thing(
    number: usize,
    a: usize,
    b: usize,
    thing: *const usize,
    drawing: *const u32,
    c: usize,
    data: usize,
    d: usize,
    e: usize,
    f: usize,
    g: usize,
) {
    original!(1, (usize, usize, usize, *const usize, *const u32, usize, usize, usize, usize, usize, usize) -> (),
        (number, a, b, thing, drawing, c, data, d, e, f, g));
    if data == 0 || !motion::active() {
        return;
    }
    // SAFETY: the same reads as in the game's function, and two unused places in what it has just written.
    unsafe {
        let at = thing.read();
        if at != 0 && drawing.read() == GAME_MOTION {
            tell(at, jitter::frame());
        }
        let marks = thread::marks();
        if marks & thread::SURFACES == 0 {
            return;
        }
        let place = if at == 0 { 0 } else { past(at) };
        let row = (data + INSTANCE_ROW as usize * 16) as *mut u32;
        row.add(2).write(if place == 0 { 0 } else { MARK });
        row.add(3).write(place);
        let others = if number as u32 == 0 { marks & !thread::MOVING } else { marks };
        thread::set(marks, if place != 0 { others | thread::MOVING } else { others });
    }
}

/// The game draws one or more things of a kind.
unsafe extern "system" fn on_draw(a: usize, b: usize, c: usize, things: usize, count: u32, drawing: usize) {
    original!(2, (usize, usize, usize, usize, u32, usize) -> (), (a, b, c, things, count, drawing));
    let marks = thread::marks();
    thread::set(marks, marks & !thread::MOVING);
}
