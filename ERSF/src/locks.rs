//! The engine's signals and locks, five classes that each hold a handle of Windows. Every map object has one of the signals,
//! so loading and unloading a piece of the map made and closed hundreds of handles in one frame, each with a call into
//! the operating system. Here they are numbers in memory, in the place where the handle was.
//!
//! While the repair is off, every one of them is the game's own again, see `ersf_core::lend`. Those that were made before the mod came
//! are taken over at their next use.
use std::{
    cell::Cell,
    mem::transmute,
    ops::Range,
    sync::{
        Mutex as Guard,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    thread::{sleep, spawn},
    time::Duration,
};

use elden_common::{hook, log, memory, module, pattern::Pattern, rtti};
use ersf_core::{
    lend::{self, Class as Lending, ask},
    signal::{Gate, Mutex, ReadWrite, Semaphore, Signal},
    sleep::Wait,
};
use windows::{
    Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0},
        System::{
            LibraryLoader::{GetModuleHandleW, GetProcAddress},
            Threading::{ReleaseSemaphore, WaitForSingleObject},
        },
    },
    core::{s, w},
};

use crate::settings::FAST_LOCKS;

macro_rules! count {
    ($name:ident) => {
        #[cfg(feature = "rig")]
        crate::stats::$name.add(1);
    };
}

/// What the engine's functions return.
const DONE: u32 = 0;
const NOT_NOW: u32 = 0xFFFF_FFFE;
const TIME_OVER: u32 = 0xFFFF_FFFD;
const FAILED: u32 = 0xFFFF_FFFC;

/// All five classes: the function table, then the handle.
type This = *mut u64;

/// The game's own functions.
macro_rules! originals {
    ($($name:ident)*) => { $(static $name: AtomicUsize = AtomicUsize::new(0);)* };
}
originals! {
    SIGNAL_NEW SIGNAL_DELETE SIGNAL_SET SIGNAL_SET2 SIGNAL_WAIT SIGNAL_TRY SIGNAL_FREE
    GATE_NEW GATE_DELETE GATE_SET GATE_WAIT GATE_TRY GATE_FREE
    SEMAPHORE_NEW SEMAPHORE_DELETE SEMAPHORE_WAIT SEMAPHORE_TRY SEMAPHORE_GIVE SEMAPHORE_GIVE_MANY SEMAPHORE_FREE
    LOCK_NEW LOCK_DELETE LOCK_FREE LOCK_WRITE LOCK_TRY_WRITE LOCK_TRY_WRITE2 LOCK_END_WRITE LOCK_END_WRITE2 LOCK_READ LOCK_TRY_READ LOCK_END_READ
    MUTEX_NEW MUTEX_DELETE MUTEX_FREE MUTEX_LOCK MUTEX_TRY MUTEX_UNLOCK
}

macro_rules! original {
    ($name:ident ($($arg:expr),*) : $type:ty) => {
        // SAFETY: the game's function, with the arguments it was called with.
        unsafe { transmute::<usize, $type>($name.load(Relaxed))($($arg),*) }
    };
}

type Plain = unsafe extern "system" fn(This) -> u32;
type Timed = unsafe extern "system" fn(This, i32) -> u32;
type Flag = unsafe extern "system" fn(This, u8) -> u32;
type Free = unsafe extern "system" fn(This, u64) -> This;
type Delete = unsafe extern "system" fn(This);

static SIGNAL_TABLE: AtomicUsize = AtomicUsize::new(0);
static GATE_TABLE: AtomicUsize = AtomicUsize::new(0);
static SEMAPHORE_TABLE: AtomicUsize = AtomicUsize::new(0);
static LOCK_TABLE: AtomicUsize = AtomicUsize::new(0);
static MUTEX_TABLE: AtomicUsize = AtomicUsize::new(0);

/// The handle of one of the game's own.
unsafe fn handle(place: This) -> HANDLE {
    // SAFETY: a living object.
    HANDLE(unsafe { place.add(1).read() } as *mut _)
}

/// Takes what it is there for, if that is possible at once.
unsafe fn takes(place: This) -> bool {
    // SAFETY: a living object.
    unsafe { WaitForSingleObject(handle(place), 0) == WAIT_OBJECT_0 }
}

/// How often the owner has to unlock a mutex of Windows until it is free, minus one: 1 is free.
unsafe fn mutex_count(place: This) -> Option<i32> {
    type Query = unsafe extern "system" fn(HANDLE, u32, *mut [i32; 2], u32, *mut u32) -> i32;
    static QUERY: AtomicUsize = AtomicUsize::new(0);
    // SAFETY: a function that Windows has had for ever, or none; then the mutex stays what it is.
    unsafe {
        if QUERY.load(Relaxed) == 0 {
            let found = GetProcAddress(GetModuleHandleW(w!("ntdll.dll")).ok()?, s!("NtQueryMutant"))?;
            QUERY.store(found as usize, Relaxed);
        }
        let mut about = [0i32; 2];
        let result = transmute::<usize, Query>(QUERY.load(Relaxed))(handle(place), 0, &mut about, 8, std::ptr::null_mut());
        (result >= 0).then_some(about[0])
    }
}

/// How the five classes change places with the game's own.
macro_rules! lending {
    ($class:ident, $ours:ty, $words:literal, |$place:ident, $this:ident, $rest:ident| $make:expr, $delete:ident, |$old:ident| $look:expr) => {
        enum $class {}
        impl Lending for $class {
            type Ours = $ours;
            const WORDS: usize = $words;
            // SAFETY of all: as the trait asks for.
            unsafe fn make($place: This, $this: *const u64, $rest: u32) {
                let _ = $this;
                $make;
            }
            unsafe fn close(place: This) {
                original!($delete(place): Delete)
            }
            unsafe fn rest($old: This) -> Option<u32> {
                unsafe { $look }
            }
        }
    };
}

lending!(Signals, Signal, 2, |place, this, on| original!(SIGNAL_NEW(place, on as u8): Flag2), SIGNAL_DELETE, |place| Some(takes(place).into()));
lending!(Gates, Gate, 2, |place, this, on| original!(GATE_NEW(place, on as u8): Flag2), GATE_DELETE, |place| Some(takes(place).into()));
lending!(Semaphores, Semaphore, 3, |place, this, count| {
    // SAFETY: a semaphore, whose numbers are there before anything else.
    let most = unsafe { this.add(2).cast::<[u32; 2]>().read()[1] };
    original!(SEMAPHORE_NEW(place, count, most, 0): Counted)
}, SEMAPHORE_DELETE, |place| {
    let (most, mut before) = (place.add(2).cast::<[u32; 2]>().read()[1], 0);
    // It tells what it had before. It takes no more only if it is full.
    Some(if ReleaseSemaphore(handle(place), 1, Some(&mut before)).is_ok() { before as u32 } else { most })
});
lending!(Locks, ReadWrite, 5, |place, this, _rest| original!(LOCK_NEW(place): New), LOCK_DELETE, |place| {
    (lock_try_write_original(place) == DONE).then(|| {
        lock_end_write_original(place);
        0
    })
});
/// SAFETY of both: a living read and write lock.
unsafe fn lock_try_write_original(place: This) -> u32 {
    original!(LOCK_TRY_WRITE(place): Plain)
}
unsafe fn lock_end_write_original(place: This) {
    original!(LOCK_END_WRITE(place): Plain);
}
lending!(Mutexes, Mutex, 2, |place, this, _rest| original!(MUTEX_NEW(place): New), MUTEX_DELETE, |place| {
    (mutex_count(place) == Some(1)).then_some(0)
});
type New = unsafe extern "system" fn(This) -> This;
type Flag2 = unsafe extern "system" fn(This, u8) -> This;
type Counted = unsafe extern "system" fn(This, u32, u32, usize) -> This;

/// The deleting destructors close the handles and give the memory back. Closing -1 does nothing.
macro_rules! free {
    ($detour:ident, $class:ty, $original:ident, $places:expr) => {
        unsafe extern "system" fn $detour(this: This, flags: u64) -> This {
            // SAFETY: the object is alive until the original is through, and as large as $places handles.
            unsafe {
                if lend::end::<$class>(this) {
                    (1..=$places).for_each(|i| this.add(i).write(u64::MAX));
                }
            }
            original!($original(this, flags): Free)
        }
    };
}

/// The others leave an object behind that is never used again.
macro_rules! delete {
    ($detour:ident, $class:ty, $original:ident) => {
        unsafe extern "system" fn $detour(this: This) {
            // SAFETY: the object is alive.
            if unsafe { !lend::end::<$class>(this) } {
                return original!($original(this): Delete);
            }
            // SAFETY: as above.
            unsafe { this.add(1).write(0) };
        }
    };
}

/// Fills a new object.
unsafe fn made<C: Lending>(this: This, table: &AtomicUsize, rest: u32) -> This {
    // SAFETY: the memory of the new object, as promised by the caller.
    unsafe {
        this.write(table.load(Relaxed) as u64);
        lend::begin::<C>(this, rest);
    }
    this
}

/// Asks ours, or the game's function about the game's own.
macro_rules! answer {
    ($class:ty, $this:ident, |$ours:ident| $answer:expr, $original:ident ($($arg:expr),*) : $type:ty) => {{
        let theirs = |object: This| {
            count!(THEIRS);
            original!($original(object $(, $arg)*): $type)
        };
        // SAFETY of all: the game calls the functions with a living object of the class.
        unsafe { ask::<$class, u32>($this, |$ours| $answer, theirs) }
    }};
}

fn done<T>(_: T) -> u32 {
    DONE
}

fn now(taken: bool) -> u32 {
    if taken { DONE } else { NOT_NOW }
}

fn in_time(taken: bool) -> u32 {
    if taken { DONE } else { TIME_OVER }
}

fn allowed(given: bool) -> u32 {
    if given { DONE } else { FAILED }
}

unsafe extern "system" fn signal_new(this: This, on: u8) -> This {
    count!(SIGNAL_NEW);
    // SAFETY: room for an object. So in the other four.
    unsafe { made::<Signals>(this, &SIGNAL_TABLE, u32::from(on != 0)) }
}

delete!(signal_delete, Signals, SIGNAL_DELETE);
free!(signal_free, Signals, SIGNAL_FREE, 1);

fn set(signal: &Signal, on: u8) -> Option<u32> {
    count!(SIGNAL_SET);
    if on != 0 { signal.turn_on() } else { signal.turn_off() }.map(done)
}

unsafe extern "system" fn signal_set(this: This, on: u8) -> u32 {
    answer!(Signals, this, |s| set(s, on), SIGNAL_SET(on): Flag)
}

unsafe extern "system" fn signal_set2(this: This, on: u8) -> u32 {
    answer!(Signals, this, |s| set(s, on), SIGNAL_SET2(on): Flag)
}

unsafe extern "system" fn signal_wait(this: This, time: i32) -> u32 {
    let wait = Wait::new(time);
    answer!(Signals, this, |s| {
        count!(SIGNAL_WAIT);
        if s.is_on()? {
            return Some(DONE);
        }
        count!(SIGNAL_SLEPT);
        s.wait(wait.until()).map(in_time)
    }, SIGNAL_WAIT(wait.micros()): Timed)
}

unsafe extern "system" fn signal_try(this: This) -> u32 {
    answer!(Signals, this, |s| s.is_on().map(now), SIGNAL_TRY(): Plain)
}

unsafe extern "system" fn gate_new(this: This, on: u8) -> This {
    unsafe { made::<Gates>(this, &GATE_TABLE, u32::from(on != 0)) }
}

delete!(gate_delete, Gates, GATE_DELETE);
free!(gate_free, Gates, GATE_FREE, 1);

unsafe extern "system" fn gate_set(this: This) -> u32 {
    count!(GATE);
    answer!(Gates, this, |g| g.turn_on().map(done), GATE_SET(): Plain)
}

unsafe extern "system" fn gate_wait(this: This, time: i32) -> u32 {
    let wait = Wait::new(time);
    answer!(Gates, this, |g| g.wait(wait.until()).map(in_time), GATE_WAIT(wait.micros()): Timed)
}

unsafe extern "system" fn gate_try(this: This) -> u32 {
    answer!(Gates, this, |g| g.try_pass().map(now), GATE_TRY(): Plain)
}

/// Behind the handle: how many at first, how many at most.
unsafe extern "system" fn semaphore_new(this: This, count: u32, most: u32, _rest: usize) -> This {
    unsafe {
        this.add(2).cast::<[u32; 2]>().write([count, most]);
        made::<Semaphores>(this, &SEMAPHORE_TABLE, count)
    }
}

delete!(semaphore_delete, Semaphores, SEMAPHORE_DELETE);
free!(semaphore_free, Semaphores, SEMAPHORE_FREE, 1);

unsafe extern "system" fn semaphore_wait(this: This, time: i32) -> u32 {
    count!(SEMAPHORE);
    let wait = Wait::new(time);
    answer!(Semaphores, this, |s| s.take(wait.until()).map(in_time), SEMAPHORE_WAIT(wait.micros()): Timed)
}

unsafe extern "system" fn semaphore_try(this: This) -> u32 {
    answer!(Semaphores, this, |s| s.try_take().map(now), SEMAPHORE_TRY(): Plain)
}

/// How many a semaphore takes at most.
fn most(this: This) -> u32 {
    // SAFETY: a semaphore, see `semaphore_new`.
    unsafe { this.add(2).cast::<[u32; 2]>().read()[1] }
}

unsafe extern "system" fn semaphore_give(this: This) -> u32 {
    count!(SEMAPHORE);
    answer!(Semaphores, this, |s| s.give(1, most(this)).map(allowed), SEMAPHORE_GIVE(): Plain)
}

unsafe extern "system" fn semaphore_give_many(this: This, count: i32) -> u32 {
    count!(SEMAPHORE);
    answer!(Semaphores, this, |s| s.give(count as u32, most(this)).map(allowed), SEMAPHORE_GIVE_MANY(count): Timed)
}

/// An event, two mutexes and the number of readers.
unsafe extern "system" fn lock_new(this: This) -> This {
    unsafe {
        this.add(2).cast::<[u64; 2]>().write([0; 2]);
        this.add(4).cast::<i32>().write(-1);
        made::<Locks>(this, &LOCK_TABLE, 0)
    }
}

delete!(lock_delete, Locks, LOCK_DELETE);
free!(lock_free, Locks, LOCK_FREE, 3);

unsafe extern "system" fn lock_write(this: This, time: i32) -> u32 {
    count!(WRITE);
    let wait = Wait::new(time);
    answer!(Locks, this, |l| if l.try_write()? { Some(DONE) } else { l.write(wait.until()).map(in_time) }, LOCK_WRITE(wait.micros()): Timed)
}

unsafe extern "system" fn lock_try_write(this: This) -> u32 {
    answer!(Locks, this, |l| l.try_write().map(now), LOCK_TRY_WRITE(): Plain)
}

unsafe extern "system" fn lock_try_write2(this: This) -> u32 {
    answer!(Locks, this, |l| l.try_write().map(now), LOCK_TRY_WRITE2(): Plain)
}

unsafe extern "system" fn lock_end_write(this: This) -> u32 {
    answer!(Locks, this, |l| Some(done(l.end_write())), LOCK_END_WRITE(): Plain)
}

unsafe extern "system" fn lock_end_write2(this: This) -> u32 {
    answer!(Locks, this, |l| Some(done(l.end_write())), LOCK_END_WRITE2(): Plain)
}

unsafe extern "system" fn lock_read(this: This, time: i32) -> u32 {
    count!(READ);
    let wait = Wait::new(time);
    answer!(Locks, this, |l| if l.try_read()? { Some(DONE) } else { l.read(wait.until()).map(in_time) }, LOCK_READ(wait.micros()): Timed)
}

unsafe extern "system" fn lock_try_read(this: This) -> u32 {
    answer!(Locks, this, |l| l.try_read().map(now), LOCK_TRY_READ(): Plain)
}

unsafe extern "system" fn lock_end_read(this: This) -> u32 {
    answer!(Locks, this, |l| Some(done(l.end_read())), LOCK_END_READ(): Plain)
}

unsafe extern "system" fn mutex_new(this: This) -> This {
    unsafe { made::<Mutexes>(this, &MUTEX_TABLE, 0) }
}

delete!(mutex_delete, Mutexes, MUTEX_DELETE);
free!(mutex_free, Mutexes, MUTEX_FREE, 1);

unsafe extern "system" fn mutex_lock(this: This, time: i32) -> u32 {
    count!(MUTEX);
    let wait = Wait::new(time);
    answer!(Mutexes, this, |m| if m.try_lock()? { Some(DONE) } else { m.lock(wait.until()).map(in_time) }, MUTEX_LOCK(wait.micros()): Timed)
}

unsafe extern "system" fn mutex_try(this: This) -> u32 {
    answer!(Mutexes, this, |m| m.try_lock().map(now), MUTEX_TRY(): Plain)
}

unsafe extern "system" fn mutex_unlock(this: This) -> u32 {
    answer!(Mutexes, this, |m| m.unlock().map(allowed), MUTEX_UNLOCK(): Plain)
}

/// The address of one of the functions above.
#[derive(Clone, Copy)]
struct Detour(*const ());
// SAFETY: code can be shared.
unsafe impl Sync for Detour {}

/// One function of a class. Its code lies close to that of the others.
struct Function {
    pattern: &'static str,
    /// Where the pattern refers to the class's function table. Only needed if other classes have the same code.
    table: usize,
    /// The same code can be there more than once.
    detours: &'static [(Detour, &'static AtomicUsize)],
}

struct Class {
    name: &'static str,
    table: &'static AtomicUsize,
    /// Its functions look at the object again after they waited.
    looks_again: bool,
    /// The deleting destructor, the only entry of the function table.
    free: (Detour, &'static AtomicUsize),
    /// The constructor comes last: from then on there are objects of ours.
    functions: &'static [Function],
}

macro_rules! function {
    ($pattern:expr, $table:expr, $($detour:ident $original:ident),*) => {
        Function { pattern: $pattern, table: $table, detours: &[$((Detour($detour as *const ()), &$original)),*] }
    };
}

/// "Has a handle, or complain", which most functions begin with; then the line in the engine's source.
macro_rules! checked {
    ("plain", $line:expr) => {
        concat!("40 53 48 83 EC 20 48 83 79 08 00 48 8B D9 75 18 4C 8D 05 ?? ?? ?? ?? BA ", $line, " 00 00")
    };
    ("dx in bx", $line:expr) => {
        concat!("48 89 5C 24 08 57 48 83 EC 20 48 83 79 08 00 8B DA 48 8B F9 75 18 4C 8D 05 ?? ?? ?? ?? BA ", $line, " 00 00")
    };
    ("dx in di", $line:expr) => {
        concat!("48 89 5C 24 08 57 48 83 EC 20 48 83 79 08 00 8B FA 48 8B D9 75 18 4C 8D 05 ?? ?? ?? ?? BA ", $line, " 00 00")
    };
}

const DELETE: &str = "40 53 48 83 EC 20 48 8D 05 ?? ?? ?? ?? 48 8B D9 48 89 01 48 8B 49 ?? FF 15";

static CLASSES: [Class; 5] = [
    Class {
        name: "DLKR::DLPlainConditionSignal",
        table: &SIGNAL_TABLE,
        looks_again: false,
        free: (Detour(signal_free as *const ()), &SIGNAL_FREE),
        functions: &[
            function!(DELETE, 9, signal_delete SIGNAL_DELETE),
            function!("48 89 5C 24 08 57 48 83 EC 20 48 83 79 08 00 0F B6 FA 48 8B D9 75 18 4C 8D 05 ?? ?? ?? ?? BA 6D 00 00 00", 0,
                signal_set SIGNAL_SET, signal_set2 SIGNAL_SET2),
            function!(checked!("dx in bx", "8B 00"), 0, signal_wait SIGNAL_WAIT),
            function!(checked!("plain", "AF 00"), 0, signal_try SIGNAL_TRY),
            function!(concat!("48 89 4C 24 08 53 48 83 EC 30 48 C7 44 24 20 FE FF FF FF 48 8B D9 48 8D 05 ?? ?? ?? ?? 48 89 01",
                " 48 C7 41 08 00 00 00 00 44 0F B6 C2 45 33 C9 41 8D 51 01"), 25, signal_new SIGNAL_NEW),
        ],
    },
    Class {
        name: "DLKR::DLPlainSingleSignal",
        table: &GATE_TABLE,
        looks_again: false,
        free: (Detour(gate_free as *const ()), &GATE_FREE),
        functions: &[
            function!(DELETE, 9, gate_delete GATE_DELETE),
            function!("48 83 EC 28 48 8B 49 08 FF 15 ?? ?? ?? ?? 33 C0 48 83 C4 28 C3", 0, gate_set GATE_SET),
            function!("48 89 5C 24 08 57 48 83 EC 20 8B DA 48 8B F9 85 D2 75 18", 0, gate_wait GATE_WAIT),
            function!("48 83 EC 28 48 8B 49 08 33 D2 FF 15", 0, gate_try GATE_TRY),
            function!(concat!("48 89 4C 24 08 53 48 83 EC 30 48 C7 44 24 20 FE FF FF FF 48 8B D9 48 8D 05 ?? ?? ?? ?? 48 89 01",
                " 48 C7 41 08 00 00 00 00 44 0F B6 C2 45 33 C9 33 D2"), 25, gate_new GATE_NEW),
        ],
    },
    Class {
        name: "DLKR::DLPlainSemaphore",
        table: &SEMAPHORE_TABLE,
        looks_again: false,
        free: (Detour(semaphore_free as *const ()), &SEMAPHORE_FREE),
        functions: &[
            function!(DELETE, 9, semaphore_delete SEMAPHORE_DELETE),
            function!(checked!("dx in bx", "84 00"), 0, semaphore_wait SEMAPHORE_WAIT),
            function!(checked!("plain", "AA 00"), 0, semaphore_try SEMAPHORE_TRY),
            function!(checked!("plain", "CA 00"), 0, semaphore_give SEMAPHORE_GIVE),
            function!(checked!("dx in di", "E1 00"), 0, semaphore_give_many SEMAPHORE_GIVE_MANY),
            function!("48 89 4C 24 08 57 48 83 EC 30 48 C7 44 24 20 FE FF FF FF 48 89 5C 24 48 48 89 74 24 50 41 8B F8 8B F2", 0,
                semaphore_new SEMAPHORE_NEW),
        ],
    },
    Class {
        name: "DLKR::DLPlainReadWriteLock",
        table: &LOCK_TABLE,
        looks_again: true,
        free: (Detour(lock_free as *const ()), &LOCK_FREE),
        functions: &[
            function!(DELETE, 9, lock_delete LOCK_DELETE),
            function!(checked!("plain", "E3 00"), 0, lock_try_write LOCK_TRY_WRITE, lock_try_write2 LOCK_TRY_WRITE2),
            function!(checked!("plain", "0B 01"), 0, lock_end_write LOCK_END_WRITE, lock_end_write2 LOCK_END_WRITE2),
            function!(checked!("dx in di", "A2 00"), 0, lock_write LOCK_WRITE),
            function!("48 89 5C 24 10 57 48 83 EC 20 48 83 79 08 00 8B FA", 0, lock_read LOCK_READ),
            function!("48 89 5C 24 08 57 48 83 EC 20 48 83 79 08 00 48 8B D9", 0, lock_try_read LOCK_TRY_READ),
            function!(checked!("plain", "A6 01"), 0, lock_end_read LOCK_END_READ),
            function!(concat!("48 89 4C 24 08 53 48 83 EC 30 48 C7 44 24 20 FE FF FF FF 48 8B D9 48 8D 05 ?? ?? ?? ?? 48 89 01",
                " 33 C0 48 89 41 08 48 89 41 10 48 89 41 18 C7 41 20 FF FF FF FF"), 25, lock_new LOCK_NEW),
        ],
    },
    Class {
        name: "DLKR::DLPlainMutex",
        table: &MUTEX_TABLE,
        looks_again: false,
        free: (Detour(mutex_free as *const ()), &MUTEX_FREE),
        functions: &[
            function!(DELETE, 9, mutex_delete MUTEX_DELETE),
            function!(checked!("dx in di", "79 00"), 0, mutex_lock MUTEX_LOCK),
            function!(checked!("plain", "9D 00"), 0, mutex_try MUTEX_TRY),
            function!(checked!("plain", "BA 00"), 0, mutex_unlock MUTEX_UNLOCK),
            function!(concat!("48 89 4C 24 08 53 48 83 EC 30 48 C7 44 24 20 FE FF FF FF 48 8B D9 48 8D 05 ?? ?? ?? ?? 48 89 01",
                " 48 C7 41 08 00 00 00 00 45 33 C0"), 25, mutex_new MUTEX_NEW),
        ],
    },
];

/// How far the functions of a class are from each other at most.
const AROUND: usize = 0x1000;

/// The code of a class that took part, for finding out who is in there.
struct Code {
    area: Range<usize>,
    table: usize,
    looks_again: bool,
}

impl Class {
    /// Finds everything first, so that a class is replaced as a whole or not at all.
    fn replace(&self) -> Result<Code, String> {
        let game = module::game();
        let table = rtti::vtable(self.name).ok_or("no such class")?;
        // SAFETY: the function table of a class with at least one function.
        let free = unsafe { (table as *const usize).read() };
        if !game.is_code(free) {
            return Err("no destructor".into());
        }
        // SAFETY: inside of the game's code, which is much larger than this.
        let near = unsafe { std::slice::from_raw_parts((free - AROUND) as *const u8, 2 * AROUND) };
        let mut all = vec![(free, self.free)];
        for f in self.functions {
            let found: Vec<usize> = Pattern::new(f.pattern)
                .find_in(near)
                .into_iter()
                .map(|at| free - AROUND + at)
                .filter(|at| f.table == 0 || elden_common::pattern::relative(at + f.table, 4) == table)
                .collect();
            if found.len() != f.detours.len() {
                return Err(format!("the code {} is there {} times instead of {}", &f.pattern[..23], found.len(), f.detours.len()));
            }
            all.extend(found.into_iter().zip(f.detours.iter().copied()));
        }
        self.table.store(table, Relaxed);
        let ends = all.iter().map(|(at, _)| module::function_end(*at).unwrap_or(at + 0x100));
        let area = all.iter().map(|(at, _)| *at).min().unwrap_or(free)..ends.max().unwrap_or(free);
        let all: Vec<_> = all.into_iter().map(|(at, (detour, original))| (at, detour.0 as usize, original)).collect();
        // SAFETY: the starts of functions that take what the detours take.
        unsafe { hook::functions_into(&all) }?;
        Ok(Code { area, table, looks_again: self.looks_again })
    }
}

/// How far up the stack a function of these classes is, when its thread waits in Windows. Programs that show something over the game
/// put functions of their own between them.
const DEPTH: usize = 512;
/// Its own part of the stack.
const FRAME: usize = 16;

/// Lets the objects change that were there before the mod. For that it has to know which thread waits for one of them right now.
fn adopt(classes: &[Code]) -> Result<usize, &'static str> {
    let own = module::own().ok_or("this DLL isn't found")?;
    let mut code: Vec<Range<usize>> = own.sections.iter().filter(|s| s.executable).map(|s| s.start..s.start + s.size).collect();
    code.extend(hook::rooms());
    code.extend(classes.iter().map(|c| c.area.clone()));
    for _ in 0..1000 {
        lend::nobody_is_inside();
        let (between, fits) = (Cell::new(false), Cell::new(true));
        let all = hook::look_at_threads(
            |thread| {
                // On its way in or out. It may have read the object already, or not yet.
                between.set(between.get() || code.iter().any(|c| c.contains(&thread.at)));
                let near = &thread.stack[..thread.stack.len().min(DEPTH)];
                for (i, word) in near.iter().enumerate() {
                    let Some(class) = classes.iter().find(|c| c.area.contains(word)) else { continue };
                    // All functions that wait keep the object in a register, which the next ones either leave alone or put on the stack.
                    let around = &near[..(i + FRAME).min(near.len())];
                    for object in thread.registers.iter().chain(around) {
                        if object % 8 == 0 && memory::read(*object) == Some(class.table) {
                            fits.set(fits.get() && lend::is_inside(thread.number, *object, class.looks_again));
                        }
                    }
                }
            },
            || {
                if !between.get() && fits.get() {
                    lend::adopt_all();
                }
            },
        );
        if !fits.get() {
            return Err("too many threads wait");
        }
        if all && !between.get() {
            return Ok(lend::inside());
        }
        sleep(Duration::from_millis(1));
    }
    Err("the threads never stand still")
}

/// Whether the functions are replaced.
static STARTED: Guard<bool> = Guard::new(false);

/// Puts the setting to work. Changes the game's code only once it is needed.
pub fn apply() {
    let mut started = STARTED.lock().unwrap_or_else(|e| e.into_inner());
    lend::lend_all(!FAST_LOCKS.on());
    if *started || !FAST_LOCKS.on() {
        return;
    }
    *started = true;
    let (mut done, mut code) = (Vec::new(), Vec::new());
    for class in &CLASSES {
        match class.replace() {
            Ok(found) => {
                done.push(class.name.trim_start_matches("DLKR::DLPlain"));
                code.push(found);
            }
            Err(e) => log!("{} stays as it is: {e}", class.name),
        }
    }
    log!("fast locks: {}", done.join(", "));
    match adopt(&code) {
        Ok(n) => {
            log!("locks from before are taken over, {n} are waited for");
            // By then every thread that was about to turn something on has done so.
            spawn(|| {
                sleep(Duration::from_secs(1));
                lend::settle();
            });
        }
        Err(e) => log!("locks from before stay as they are: {e}"),
    }
}
