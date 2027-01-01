//! All that the engine writes for one frame, constants, bones, where each tuft of grass stands, goes into one buffer of 160 MB. What
//! the graphics card is done with comes back only once per frame, and when there is no room left the engine goes on with a null address
//! and crashes. The original game wasn't seen to get there: it takes up to 48 MB. With more grass a frame takes up to 90 MB while the
//! camera turns fast and 125 MB after a fast travel, and a card that is busy holds on to two or three of them. Here whoever finds no
//! room takes back what the card is done with, and waits for the card if that isn't enough.
#[cfg(any(windows, test))]
use std::time::{Duration, Instant};

/// How long the game may stand still for the card.
#[cfg(windows)]
const PATIENCE: Duration = Duration::from_secs(2);
/// The same while nothing is with the card: another thread may just be handing over what it has written.
#[cfg(windows)]
const MOMENT: Duration = Duration::from_millis(50);

/// What a tuft of grass takes of that memory, with all else that is drawn: 480 to 610 bytes were measured.
const PER_TUFT: u64 = 800;

/// How many tufts of grass one frame may draw with grass that grows `scale` times as far, if the game itself allows `own` of them: the
/// ground that it stands on grows with the square of that. But never so many that a single frame doesn't fit into the `memory` for
/// its data. 0 means that there is no limit, which stays.
pub fn tufts(own: i32, scale: f32, memory: u64) -> i32 {
    if own <= 0 || scale <= 1.0 {
        return own;
    }
    let more = f64::from(own) * f64::from(scale) * f64::from(scale);
    let fit = i32::try_from(memory / PER_TUFT).unwrap_or(i32::MAX);
    more.min(f64::from(fit.max(own))).round() as i32
}

/// What came of it, and how long it took. `take` gives 0 as long as there is no room. `waits` says whether the card has something
/// that will come back; while another thread looks through the list of that, it is empty for a moment. So this only gives up
/// after `patience`, or when there was nothing for as long as `moment`.
#[cfg(any(windows, test))]
fn until_there_is_room(
    take: impl Fn() -> usize,
    collect: impl Fn(),
    waits: impl Fn() -> bool,
    patience: Duration,
    moment: Duration,
) -> (usize, Duration) {
    let begin = Instant::now();
    let mut waited = begin;
    loop {
        if waits() {
            waited = Instant::now();
        }
        collect();
        let block = take();
        let time = begin.elapsed();
        if block != 0 || time > patience || waited.elapsed() > moment {
            return (block, time);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(windows)]
pub use game::{have, size};

#[cfg(windows)]
mod game {
    use std::{
        mem::transmute,
        sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed},
    };

    use super::{MOMENT, PATIENCE, until_there_is_room};
    use crate::{hook, log, module, pattern, pattern::Pattern};

    /// What the engine keeps about such a buffer.
    #[repr(C)]
    struct Heap {
        _0: [usize; 20],
        /// Two lists of blocks that the card may still read.
        waiting: [AtomicUsize; 2],
        from: u64,
        to: u64,
    }

    type Take = unsafe extern "system" fn(*const Heap, u64, u64) -> usize;
    type Collect = unsafe extern "system" fn(*const Heap);

    /// Gives a block of a buffer, or 0. Takes the buffer's lock for that.
    static TAKE: AtomicUsize = AtomicUsize::new(0);
    /// Takes back all blocks that the card is done with, under the same lock.
    static COLLECT: AtomicUsize = AtomicUsize::new(0);
    static SIZE: AtomicU64 = AtomicU64::new(0);
    static TOLD: AtomicU32 = AtomicU32::new(0);

    /// How many bytes the largest of these buffers holds: the one for the data of a frame. 0 as long as nothing was taken from it.
    pub fn size() -> u64 {
        SIZE.load(Relaxed)
    }

    unsafe extern "system" fn take(heap: *const Heap, size: u64, grain: u64) -> usize {
        // SAFETY: the engine's own functions and its living buffer, whose lock isn't held here.
        unsafe {
            let original = || transmute::<usize, Take>(TAKE.load(Relaxed))(heap, size, grain);
            let block = original();
            let all = (*heap).to.wrapping_sub((*heap).from);
            if block != 0 {
                if all > SIZE.load(Relaxed) {
                    SIZE.store(all, Relaxed);
                }
                return block;
            }
            let collect = || transmute::<usize, Collect>(COLLECT.load(Relaxed))(heap);
            let waits = || (*heap).waiting.iter().any(|w| w.load(Relaxed) != 0);
            let (block, time) = until_there_is_room(original, collect, waits, PATIENCE, MOMENT);
            if TOLD.fetch_add(1, Relaxed) < 10 {
                let how = if block == 0 { "found none" } else { "made some" };
                log!("no room left in {} MB of memory for a frame, {how} in {:.1} ms", all >> 20, time.as_secs_f64() * 1000.0);
            }
            block
        }
    }

    // The first bytes of all three may be a jump to another mod, so they are searched for from the sixth or seventh on.
    /// The function inside of `take` that searches, with the lock held. There is a second one that nothing uses.
    const SEARCH: &str = "55 56 41 55 41 56 41 57 48 83 EC 20 48 8B 81 D0 00 00 00 4C 8D 72 FF";
    const SEARCH_AT: usize = 5;
    const OUTER: &str = "57 48 83 EC 40 48 C7 44 24 20 FE FF FF FF 48 89 5C 24 50 48 89 6C 24 58 48 89 74 24 68 49 8B D8 48 8B EA 48 8B F1 \
                         49 8D 40 FF 49 85 C0 74 04 33 C0 EB 4C 48 8D B9 D8 00 00 00";
    const OUTER_AT: usize = 5;
    /// In `take`, from its start: the call of `SEARCH`.
    const CALL: usize = 0x70;
    const GIVE: &str = "41 55 41 56 41 57 48 81 EC 80 00 00 00 48 C7 44 24 20 FE FF FF FF 49 89 5B 10";
    const GIVE_AT: usize = 6;

    fn install() -> Result<(), &'static str> {
        let code = |text: &str, at: usize| Pattern::new(text).find_all(module::game()).into_iter().map(move |found| found - at);
        let mut search = code(SEARCH, SEARCH_AT);
        let (Some(search), None) = (search.next(), search.next()) else { return Err("what searches for room isn't found") };
        let mut give = code(GIVE, GIVE_AT);
        let (Some(give), None) = (give.next(), give.next()) else { return Err("what takes room back isn't found") };
        // SAFETY: a call instruction in code that a pattern matched.
        let calls = |at: usize| unsafe { *((at + CALL) as *const u8) == 0xE8 && pattern::relative(at + CALL + 1, 4) == search };
        let mut outer = code(OUTER, OUTER_AT).filter(|&at| calls(at));
        let (Some(outer), None) = (outer.next(), outer.next()) else { return Err("what gives room isn't found") };
        COLLECT.store(give, Relaxed);
        // SAFETY: the start of a function that takes and gives what `take` does.
        unsafe { hook::function_into(outer, take as *const () as usize, &TAKE) }.map_err(|_| "its code can't be changed")
    }

    /// Each of our mods can call this at its start, so that it is done whichever of them are there.
    pub fn have() {
        if let Err(e) = install() {
            log!("the memory for the data of a frame: {e}. The game crashes when it is full, as before");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    const LONG: Duration = Duration::from_secs(60);
    const SHORT: Duration = Duration::from_millis(5);

    /// A buffer with room for two frames and a card that finishes one of them after a few questions.
    #[test]
    fn waits_for_the_card() {
        let (asked, room) = (Cell::new(0), Cell::new(0));
        let collect = || {
            asked.set(asked.get() + 1);
            if asked.get() == 4 {
                room.set(1);
            }
        };
        let (block, _) = until_there_is_room(|| room.get() * 7, collect, || true, LONG, SHORT);
        assert_eq!((block, asked.get()), (7, 4));
    }

    #[test]
    fn takes_back_before_it_waits() {
        let room = Cell::new(0);
        let (block, time) = until_there_is_room(|| room.get(), || room.set(3), || true, LONG, LONG);
        assert_eq!(block, 3);
        assert!(time < LONG);
    }

    /// Several threads find no room at once. While one of them looks through what the card holds, the others see nothing there.
    #[test]
    fn others_look_at_the_same_time() {
        let asked = Cell::new(0);
        let waits = || {
            asked.set(asked.get() + 1);
            asked.get() % 2 == 1
        };
        let take = || if asked.get() > 300 { 5 } else { 0 };
        assert_eq!(until_there_is_room(take, || (), waits, LONG, Duration::from_millis(200)).0, 5);
    }

    /// The game's own numbers: 163,840 tufts and 160 MB.
    #[test]
    fn a_frame_of_grass_fits() {
        const OWN: i32 = 163_840;
        const MEMORY: u64 = 160 << 20;
        assert_eq!(tufts(OWN, 1.0, MEMORY), OWN);
        for scale in [1.25, 1.5, 2.5, 4.0] {
            let most = tufts(OWN, scale, MEMORY);
            assert!(most > OWN && most as u64 * 600 + (40 << 20) <= MEMORY, "{scale}: {most}");
        }
        // Nobody knows yet how large it is: no more than the game dares.
        assert_eq!(tufts(OWN, 2.5, 0), OWN);
        assert_eq!(tufts(OWN, 1.1, 1 << 40), 198_246);
        assert_eq!(tufts(0, 4.0, MEMORY), 0);
        assert_eq!(tufts(i32::MAX, 4.0, u64::MAX), i32::MAX);
    }

    /// One frame alone is larger than the buffer, or the card is gone: the game doesn't stand still for ever.
    #[test]
    fn gives_up() {
        assert_eq!(until_there_is_room(|| 0, || (), || false, LONG, SHORT).0, 0);
        assert_eq!(until_there_is_room(|| 0, || (), || true, SHORT, LONG).0, 0);
    }
}
