//! What "Maximum" means: for each entry of its graphics menu the game has a table with one row per choice, and copies the
//! chosen rows into use whenever a choice changes. Here the last row gets better than the game makes it.
use std::sync::{
    Mutex,
    atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed},
};

use elden_common::{
    config,
    hook::{self, Registers},
    log,
    numbers::Numbers,
    pattern,
};

use crate::{
    rays,
    settings::{LIGHTS, SHADOW_RESOLUTION},
};

/// Where the object with everything about drawing has the chosen rows, those in use, and the tables.
static CHOSEN: AtomicUsize = AtomicUsize::new(0);
static IN_USE: AtomicUsize = AtomicUsize::new(0);
static TABLES: AtomicUsize = AtomicUsize::new(0);

/// An entry of the menu: its number, where its table begins and how long a row is.
struct Entry(usize, usize, usize);

const SHADOWS: Entry = Entry(5, 0xF8, 0x1C);
const LAMPS: Entry = Entry(6, 0x184, 0xC);
const EFFECTS: Entry = Entry(7, 0x1C0, 0x28);
/// The number of the entry for ray tracing. Row 0 is off.
const RAYS: usize = 12;

/// The last row, "Maximum".
const MAXIMUM: usize = 4;

/// In a row of `SHADOWS`: what the size that the map asks for is multiplied with, and the largest size.
const TIMES: usize = 0x4;
const LARGEST: usize = 0x10;
/// In a row of `LAMPS`: a factor for the distance at which they go out.
const LAMP_DISTANCE: usize = 0x0;
/// In a row of `EFFECTS`: factors for the distances at which they get simpler, and vanish.
const EFFECT_DISTANCES: [usize; 4] = [0x14, 0x18, 0x1C, 0x20];

pub fn follow() {
    let copying = pattern::find("quality", "48 8D B9 ?? ?? ?? ?? 4C 8D A1 ?? ?? ?? ?? 48 8B D7 49 8B CC E8");
    // The copying of the shadows' row, which begins at 0xF8 and is 0x1C long.
    let shadows = pattern::find(
        "quality of shadows",
        "49 63 86 ?? ?? ?? ?? 48 6B D0 1C 49 8B 86 ?? ?? ?? ?? 49 8B 8E ?? ?? ?? ?? 0F 10 84 02 F8 00 00 00",
    );
    let (Some(copying), Some(shadows)) = (copying, shadows) else { return };
    // SAFETY: offsets inside of instructions that the patterns matched.
    let offset = |at: usize| unsafe { (at as *const u32).read_unaligned() } as usize;
    let chosen = offset(copying + 3);
    if offset(shadows + 3) != chosen + SHADOWS.0 * 4 {
        return log!("quality: the tables are different, they stay as they are");
    }
    CHOSEN.store(chosen, Relaxed);
    IN_USE.store(offset(copying + 10), Relaxed);
    TABLES.store(offset(shadows + 14), Relaxed);
    // SAFETY: the two instructions are only reached from above.
    if let Err(e) = unsafe { hook::place(copying, on_copying) } {
        log!("quality: {e}");
    }
}

/// Every frame, before the game compares the chosen rows with those in use.
unsafe extern "system" fn on_copying(registers: &mut Registers) {
    static SEEN: AtomicU32 = AtomicU32::new(0);
    static OWN: Mutex<(Numbers<i32>, Numbers<f32>)> = Mutex::new((Numbers::new(), Numbers::new()));
    let context = registers.rcx as usize;
    // Known before the maps are made, so that they get their size at once.
    // SAFETY: one of the chosen rows, which the game is about to compare.
    let traced = unsafe { *((context + CHOSEN.load(Relaxed) + RAYS * 4) as *const u32) } != 0;
    rays::expect(traced);
    let traced = traced && rays::draw_shadows();
    let now = config::generation() << 1 | u32::from(traced);
    if SEEN.load(Relaxed) == now {
        return;
    }
    // SAFETY: the game is about to read the same places.
    unsafe {
        let tables = ((context + TABLES.load(Relaxed)) as *const usize).read();
        if tables == 0 {
            return;
        }
        SEEN.store(now, Relaxed);
        let row = |e: &Entry| tables + e.1 + MAXIMUM * e.2;
        let renew = |e: &Entry| ((context + IN_USE.load(Relaxed) + e.0 * 4) as *mut u32).write(u32::MAX);

        let mut own = OWN.lock().unwrap_or_else(|e| e.into_inner());
        let (whole, numbers) = &mut *own;
        whole.from_the_start();
        numbers.from_the_start();
        let mut set = |e: &Entry, place: usize, rule: &dyn Fn(i32) -> i32| {
            let at = (row(e) + place) as *mut i32;
            if let Some(new) = whole.change(at.read_unaligned(), rule) {
                at.write_unaligned(new);
                renew(e);
            }
        };
        let size = match SHADOW_RESOLUTION.index() {
            // The edges that rays draw don't show how fine the map is.
            0 if traced => 0,
            0 => 2,
            chosen => chosen - 1,
        };
        set(&SHADOWS, TIMES, &|own| [own, own.max(3), own.max(4)][size]);
        set(&SHADOWS, LARGEST, &|own| [own, own.max(6144), own.max(8192)][size]);

        let further = LIGHTS.get();
        let mut scale = |e: &Entry, place: usize| {
            let at = (row(e) + place) as *mut f32;
            if let Some(new) = numbers.change(at.read_unaligned(), |own| own * further) {
                at.write_unaligned(new);
                renew(e);
            }
        };
        scale(&LAMPS, LAMP_DISTANCE);
        for place in EFFECT_DISTANCES {
            scale(&EFFECTS, place);
        }
    }
}
