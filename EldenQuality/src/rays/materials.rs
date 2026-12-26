//! Tells the own rays where a surface keeps its colour and its holes. The game's table for rays has a record for every surface
//! around the player, but only surfaces with holes get their textures there; that is all that its shadows need. Here all of them
//! get theirs, and behind them, where the game leaves room, a number that says which texture is for what.
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};

use elden_common::{hook, log, memory, pattern};

use crate::gpu::FRAME;

/// Written by `tools/materials.py`: FNV-1a of the name and the bits, sorted by the first. From the lowest bit on: coordinates in
/// the second vertex buffer, 4 bytes further than usual, 5 bits texture with the holes (31: none), 4 bits row of its tiling,
/// 5 bits texture with the colour, 4 bits row of its tiling, 6 bits row of the colour it is multiplied with.
static TABLE: &[u8] = include_bytes!("../../shaders/rays/materials.bin");
const TREE: u32 = 1 << 26;
const HOLES: u32 = 1 << 27;
const UNKNOWN: u32 = 1 << 30;
const KNOWN: u32 = 1 << 31;
/// What says where the corners are.
const CORNERS: u32 = TREE | 3;
const NO_TEXTURES: u32 = 31 << 2 | 31 << 11;

fn number(at: usize) -> u32 {
    TABLE.get(at..at + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn bits(name: &[u16]) -> u32 {
    const SPEED_TREE: [u8; 9] = *b"SpeedTree";
    if name.len() > 9 && name.iter().zip(SPEED_TREE).all(|(a, b)| *a == u16::from(b)) {
        return KNOWN | TREE;
    }
    let key = name.iter().fold(0x811C_9DC5u32, |h, c| (h ^ u32::from(*c)).wrapping_mul(0x0100_0193));
    let (mut from, mut to) = (0, TABLE.len() / 8);
    while from < to {
        let middle = (from + to) / 2;
        if number(middle * 8) < key { from = middle + 1 } else { to = middle }
    }
    if number(from * 8) == key { KNOWN | number(from * 8 + 4) } else { KNOWN | UNKNOWN }
}

/// What the game gives to write a record: name, whether there are holes, part of the model, list of records, and the addresses of
/// three tables with constants, vertices and textures.
#[repr(C)]
struct Surface {
    name: *const *const u16,
    holes: *const bool,
    part: *const u8,
    records: usize,
    tables: [*const u64; 3],
}

/// One of the values behind the shaders in a record.
#[repr(C)]
struct Argument {
    value: u64,
    kind: u32,
}

const AS_IT_IS: u32 = 4;

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
/// Begins a record with the shaders of a name, adds an address or number, and ends the record.
static BEGIN: AtomicUsize = AtomicUsize::new(0);
static ADD: AtomicUsize = AtomicUsize::new(0);
static END: AtomicUsize = AtomicUsize::new(0);
/// The game's setting that treats holes as if they weren't there.
static SOLID: AtomicUsize = AtomicUsize::new(0);
/// Jumps in the game's code: where, as they are, as they should be. Two lead around the textures of surfaces without holes. The
/// third decides whether a model that is loaded keeps such surfaces apart, with all that belongs to them.
static JUMPS: [(AtomicUsize, [u8; 2], [u8; 2]); 3] = [
    (AtomicUsize::new(0), [0x74, 0x07], [0x66, 0x90]),
    (AtomicUsize::new(0), [0x75, 0x1D], [0xEB, 0x1D]),
    (AtomicUsize::new(0), [0x74, 0x0A], [0xEB, 0x0A]),
];
static GIVING: AtomicBool = AtomicBool::new(false);
/// Whether surfaces without holes have their textures in the table too, and the frame in which the game was last told about it.
static TEXTURES: AtomicBool = AtomicBool::new(false);
static TOLD: AtomicU64 = AtomicU64::new(0);

const RECORD: &str = "80 78 53 00 74 06 48 8B 55 D0 EB 0C 48 8D 14 5B 48 8B 94 D6 ?? ?? ?? ?? E8 ?? ?? ?? ?? 84 C0 74 6A \
    48 8B 47 20 48 8B 10 48 89 55 B8 C7 45 C0 04 00 00 00 48 8D 55 B8 48 8B 4F 18 E8 ?? ?? ?? ?? \
    48 8B 47 28 48 8B 10 48 89 55 B8 C7 45 C0 04 00 00 00 48 8D 55 B8 48 8B 4F 18 E8 ?? ?? ?? ?? \
    48 8B 47 30 48 8B 10 48 89 55 B8 C7 45 C0 04 00 00 00 48 8D 55 B8 48 8B 4F 18 E8 ?? ?? ?? ?? 48 8B 4F 18 E8 ?? ?? ?? ?? B3 01";

pub fn follow() {
    let find = |pattern| pattern::find("materials for rays", pattern);
    let (Some(record), Some(solid), Some(first), Some(second), Some(third)) = (
        find(RECORD),
        find("48 8B 05 ?? ?? ?? ?? 80 B8 98 01 00 00 00 75 1E 4C 8B 07"),
        find("45 84 E4 75 07 44 38 64 24 30 74 07 B1 01 EB 05 45 32 FF 32 C9"),
        find("80 7C 24 30 00 75 1D 48 8B 15 ?? ?? ?? ?? 48 8B CF E8"),
        find("84 DB 74 0A 45 84 F6 75 05 41 B6 01 EB 03 45 32 F6"),
    ) else {
        return;
    };
    let Some(function) = elden_common::module::function_start(record) else { return };
    BEGIN.store(pattern::relative(record + 0x19, 4), Relaxed);
    ADD.store(pattern::relative(record + 0x3C, 4), Relaxed);
    END.store(pattern::relative(record + 0x83, 4), Relaxed);
    SOLID.store(pattern::relative(solid + 3, 4), Relaxed);
    // SAFETY: the function that the pattern belongs to, with its signature.
    if let Err(e) = unsafe { hook::function_into(function, write as *const () as usize, &ORIGINAL) } {
        log!("materials for rays: {e}");
        return;
    }
    JUMPS[0].0.store(first + 10, Release);
    JUMPS[1].0.store(second + 5, Release);
    JUMPS[2].0.store(third + 2, Release);
    #[cfg(feature = "rig")]
    time::follow(elden_common::module::function_start(first).unwrap_or_default());
}

/// Called every frame: whether the own rays need to know the surfaces, and whether they look for colours as well. Shadows need the
/// textures only where there are holes, and those of all others take the game's thread up to a millisecond per frame.
pub fn give(all: bool, colors: bool) {
    static JUMPED: AtomicBool = AtomicBool::new(false);
    if JUMPS.iter().any(|j| j.0.load(Acquire) == 0) {
        return;
    }
    let jump = |i: usize, on: bool| {
        let (at, before, after) = &JUMPS[i];
        // SAFETY: a jump that a pattern matched, replaced by one other instruction of the same size.
        unsafe { memory::patch(at.load(Relaxed), if on { after } else { before }) };
    };
    if GIVING.swap(all, Relaxed) != all {
        jump(2, all);
    }
    let (colors, now) = (all && colors, FRAME.load(Relaxed));
    if JUMPED.swap(colors, Relaxed) != colors {
        // A record may only point to textures that are there, and the game could be at one right now.
        TEXTURES.store(false, Relaxed);
        TOLD.store(now, Relaxed);
        jump(0, colors);
        jump(1, colors);
    } else if colors && now > TOLD.load(Relaxed) + 1 {
        TEXTURES.store(true, Relaxed);
    }
}

unsafe extern "system" fn write(surface: *const Surface, kind: u32) -> bool {
    // SAFETY: the game's own values, used as the original does; the functions were found in it.
    unsafe {
        let original: unsafe extern "system" fn(*const Surface, u32) -> bool = std::mem::transmute(ORIGINAL.load(Relaxed));
        if kind != 0 || !GIVING.load(Relaxed) {
            return original(surface, kind);
        }
        let begin: unsafe extern "system" fn(usize, *const u16) -> bool = std::mem::transmute(BEGIN.load(Relaxed));
        let add: unsafe extern "system" fn(usize, *const Argument) = std::mem::transmute(ADD.load(Relaxed));
        let end: unsafe extern "system" fn(usize) -> u32 = std::mem::transmute(END.load(Relaxed));
        let s = &*surface;
        let name = *s.name;
        let length = (0..200).take_while(|i| *name.add(*i) != 0).count();
        let name = std::slice::from_raw_parts(name, length);
        let mut bits = bits(name);
        if !*s.holes && !TEXTURES.load(Relaxed) {
            bits = bits & CORNERS | NO_TEXTURES | KNOWN;
        }
        let mut group = [0u16; 256];
        let mut at = 0;
        let mut put = |text: &mut dyn Iterator<Item = u16>| {
            for c in text {
                group[at] = c;
                at += 1;
            }
        };
        if !*s.holes {
            put(&mut "HitGroup_Dummy".encode_utf16());
        } else if *s.part.add(0x53) == 0 {
            put(&mut "HitGroup_Model[shadow]".encode_utf16());
        } else {
            put(&mut "HitGroup_".encode_utf16());
            put(&mut name.iter().copied());
            put(&mut "_[AO]".encode_utf16());
            let settings = (SOLID.load(Relaxed) as *const *const u8).read();
            if *settings.add(0x198) == 0 {
                put(&mut "_[A]".encode_utf16());
                bits |= HOLES;
            }
        }
        if !begin(s.records, group.as_ptr()) {
            return !*s.holes;
        }
        for table in s.tables {
            add(s.records, &Argument { value: *table, kind: AS_IT_IS });
        }
        add(s.records, &Argument { value: bits.into(), kind: AS_IT_IS });
        end(s.records);
        #[cfg(feature = "rig")]
        time::see(name, bits, *s.part.add(0x53));
        true
    }
}

/// How long the game's thread needs for the table.
#[cfg(feature = "rig")]
mod time {
    use std::{collections::HashSet, sync::Mutex};

    use elden_common::time::{ticks, to_ms};

    use super::*;

    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
    static SPENT: AtomicUsize = AtomicUsize::new(0);
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    static SEEN: Mutex<Option<HashSet<u32>>> = Mutex::new(None);

    pub fn follow(function: usize) {
        // SAFETY: the function that both jumps are in, with its signature.
        if let Err(e) = unsafe { hook::function_into(function, model as *const () as usize, &ORIGINAL) } {
            log!("time of materials: {e}");
        }
    }

    pub fn see(name: &[u16], bits: u32, part: u8) {
        if bits & UNKNOWN != 0 {
            let key = name.iter().fold(0u32, |h, c| h.wrapping_mul(31) ^ u32::from(*c));
            if SEEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(key) {
                log!("rays: unknown material {} ({part})", String::from_utf16_lossy(name));
            }
        }
    }

    unsafe extern "system" fn model(a: usize, b: usize, c: usize, d: u8) -> usize {
        let from = ticks();
        // SAFETY: filled before the detour went in.
        let result = unsafe {
            let original: unsafe extern "system" fn(usize, usize, usize, u8) -> usize = std::mem::transmute(ORIGINAL.load(Relaxed));
            original(a, b, c, d)
        };
        SPENT.fetch_add((ticks() - from) as usize, Relaxed);
        CALLS.fetch_add(1, Relaxed);
        result
    }

    /// Once per frame.
    pub fn tell() {
        static FRAMES: AtomicUsize = AtomicUsize::new(0);
        if FRAMES.fetch_add(1, Relaxed) % 600 == 599 {
            log!("rays: {} models took {:.3} ms per frame", CALLS.swap(0, Relaxed) / 600, to_ms(SPENT.swap(0, Relaxed) as i64) / 600.0);
        }
    }
}

#[cfg(feature = "rig")]
pub use time::tell;
