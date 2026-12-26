//! The pool that everything the processor writes for one frame comes from: how much of it a frame takes, how full it gets, who
//! takes the most, and what is in it when there is no room left. The game doesn't handle that: it draws with constants that are
//! nowhere, and crashes.
use std::{
    collections::{BTreeMap, HashMap},
    ffi::c_void,
    fmt::Write as _,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
};

use elden_common::{hook, log, module};
use windows::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;

/// Takes a block out of a heap, null when there is no room. Its callers hold the heap's lock.
const TAKE: usize = 0x1eb2d10;
/// The parts of the engine between that and whoever wants to write something.
const BETWEEN: [std::ops::Range<usize>; 2] = [0x1eab000..0x1eb4000, 0x1e90000..0x1e92000];

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static ON: AtomicBool = AtomicBool::new(false);
static POOL: Mutex<Option<Pool>> = Mutex::new(None);

#[derive(Default)]
struct Pool {
    /// Bytes and blocks of the frame that is being made, for each heap.
    now: HashMap<usize, (u64, u64)>,
    frames: HashMap<usize, Vec<(u64, u64)>>,
    /// The least free bytes, and the size.
    fullest: HashMap<usize, (u64, u64)>,
    who: HashMap<[usize; 3], (u64, u64)>,
    /// The same for the frame that took the most.
    biggest: (u64, HashMap<[usize; 3], (u64, u64)>),
    failed: u64,
}

fn with<T>(f: impl FnOnce(&mut Pool) -> T) -> Option<T> {
    POOL.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(f)
}

fn asked_by() -> [usize; 3] {
    let mut frames = [std::ptr::null_mut::<c_void>(); 16];
    // SAFETY: room for the addresses.
    let n = unsafe { RtlCaptureStackBackTrace(2, &mut frames, None) } as usize;
    let start = module::game().base;
    let mut found = [0; 3];
    let of_game = frames[..n].iter().map(|f| (*f as usize).wrapping_sub(start)).filter(|a| *a < 0x500_0000);
    for (to, from) in found.iter_mut().zip(of_game.filter(|a| !BETWEEN.iter().any(|b| b.contains(a)))) {
        *to = from;
    }
    found
}

unsafe extern "system" fn take(heap: usize, size: u64, grain: u64, d: usize) -> usize {
    // SAFETY: the game's function with its own arguments, and fields of its living heap, whose lock is held.
    unsafe {
        let original: unsafe extern "system" fn(usize, u64, u64, usize) -> usize = std::mem::transmute(ORIGINAL.load(Relaxed));
        let result = original(heap, size, grain, d);
        if !ON.load(Relaxed) {
            return result;
        }
        let at = |o: usize| ((heap + o) as *const u64).read();
        let size = size.next_multiple_of(at(0xd0).max(1));
        let who = asked_by();
        let failed = with(|p| {
            let n = p.now.entry(heap).or_default();
            *n = (n.0 + size, n.1 + 1);
            let f = p.fullest.entry(heap).or_insert((u64::MAX, 0));
            *f = (f.0.min(at(0xc8)), at(0xb8) - at(0xb0));
            let w = p.who.entry(who).or_default();
            *w = (w.0 + size, w.1 + 1);
            p.failed += (result == 0) as u64;
            p.failed
        });
        if result == 0
            && let Some(n) = failed
            && n <= 2
        {
            log!(
                "pool: NO ROOM: heap {heap:x} of {} KB in {} blocks, free {} KB, wanted {size:x} by {grain:x} for {who:x?}",
                (at(0xb8) - at(0xb0)) >> 10,
                at(0xc0),
                at(0xc8) >> 10
            );
            contents(heap);
            log!("pool: {}", report());
            elden_common::log::flush();
        }
        result
    }
}

/// What a full heap holds: blocks per queue and submission they wait for, and how far the card is.
///
/// SAFETY: a living heap whose lock is held.
unsafe fn contents(heap: usize) {
    unsafe {
        let at = |p: usize| (p as *const u64).read();
        let end = heap + 0x70;
        let mut groups: BTreeMap<u64, (u64, u64)> = Default::default();
        let mut block = at(end + 0x18) as usize;
        let mut n = 0;
        while block != end && block != 0 && n < 100_000 {
            let after = at(block + 0x18) as usize;
            // A block in use belongs to whoever has it, and most write into the first word how much they have filled.
            let tag = at(block);
            let g = groups.entry(if tag != u64::MAX && tag >> 32 != 0 { u64::MAX - 1 } else { tag }).or_default();
            *g = (g.0 + 1, g.1 + at(after + 8).wrapping_sub(at(block + 8)));
            (block, n) = (after, n + 1);
        }
        let queues = at(heap + 0x108) as usize;
        let mut text = String::new();
        for (tag, (count, size)) in &groups {
            let size = size >> 10;
            let _ = match *tag {
                u64::MAX => write!(text, " | free: {count} blocks {size} KB"),
                0xFFFF_FFFF_FFFF_FFFE => write!(text, " | in use: {count} blocks {size} KB"),
                work => {
                    let fence = at(queues + 8) as usize;
                    let done: unsafe extern "system" fn(usize) -> u64 = std::mem::transmute(at(at(fence) as usize + 64) as usize);
                    write!(text, " | waits for {work} (the card has done {}): {count} blocks {size} KB", done(fence))
                }
            };
        }
        log!("pool: heap {heap:x} holds {n} blocks{text}");
    }
}

/// Once per frame.
pub fn frame() {
    if ON.load(Relaxed) {
        with(|p| {
            let mut most = 0;
            for (heap, taken) in p.now.drain() {
                most = most.max(taken.0);
                p.frames.entry(heap).or_default().push(taken);
            }
            let who = std::mem::take(&mut p.who);
            if most > p.biggest.0 {
                p.biggest = (most, who);
            }
        });
    }
}

fn report() -> String {
    with(|p| {
        let mut text = format!("{} times no room", p.failed);
        // Descriptors of samplers, for which Direct3D allows only 2048 per heap.
        let small = p.fullest.iter().filter(|(_, (_, size))| *size < 1 << 20);
        let fullest = small.clone().max_by_key(|(_, (free, size))| (size.saturating_sub(*free)) * 1000 / size.max(&1));
        if let Some((heap, (free, size))) = fullest {
            let mut sizes: Vec<u64> = p.frames.get(heap).into_iter().flatten().map(|f| f.0).collect();
            sizes.sort_unstable();
            let _ = write!(
                text,
                "; {} small heaps, the fullest {} of {} bytes, takes {} per frame, most {}",
                small.count(),
                size.saturating_sub(*free),
                size,
                sizes.get(sizes.len() / 2).unwrap_or(&0),
                sizes.last().unwrap_or(&0)
            );
        }
        for (heap, frames) in &p.frames {
            let mut sizes: Vec<u64> = frames.iter().map(|f| f.0 >> 10).collect();
            sizes.sort_unstable();
            let (free, size) = p.fullest.get(heap).copied().unwrap_or_default();
            if size < 1 << 20 {
                continue;
            }
            let at = |share: usize| sizes[(sizes.len() - 1) * share / 100];
            let _ = write!(
                text,
                "; heap of {} KB, {} frames take {} KB, p99 {}, most {}, at the fullest {} KB",
                size >> 10,
                sizes.len(),
                at(50),
                at(99),
                at(100),
                size.saturating_sub(free) >> 10
            );
        }
        let mut who: Vec<_> = p.biggest.1.iter().collect();
        who.sort_unstable_by_key(|(_, (bytes, _))| std::cmp::Reverse(*bytes));
        let _ = write!(text, "; the biggest frame:");
        for (who, (bytes, count)) in who.iter().take(8) {
            let _ = write!(text, " {:x}<{:x}<{:x} {} KB in {count},", who[0], who[1], who[2], bytes >> 10);
        }
        text
    })
    .unwrap_or_default()
}

/// `pool`: what happened since the last time.
pub fn command() -> Result<String, String> {
    if ORIGINAL.load(Relaxed) == 0 {
        // SAFETY: the start of the function in the game version that the probe is made for.
        unsafe { hook::function_into(module::game().base + TAKE, take as *const () as usize, &ORIGINAL) }?;
    }
    let text = report();
    *POOL.lock().unwrap_or_else(|e| e.into_inner()) = Some(Pool::default());
    ON.store(true, Relaxed);
    Ok(text)
}
