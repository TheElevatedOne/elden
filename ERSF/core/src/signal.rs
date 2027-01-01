//! Signals and locks that behave like those of Windows but live in 64 bits of memory: making one, throwing it away, and
//! using it while nobody has to wait costs no call into the operating system.
//!
//! The upper half says that one of them is there. When something else stands there instead (see `lend`), a function changes
//! nothing and returns `None`: whoever called it has to look again. That never happens to one that somebody has or waits for.
use std::sync::atomic::{
    AtomicU32, AtomicU64,
    Ordering::{AcqRel, Acquire, Relaxed, Release, SeqCst},
};

use crate::sleep::{Until, thread, wake_all, wake_one, while_it_is};

/// The lower half: what changes.
const LOW: u64 = 0xFFFF_FFFF;
/// The upper half of all but the mutex.
const MARK: u64 = 0x5349_4C4B << 32;

fn ours(now: u64) -> bool {
    now & !LOW == MARK
}

/// What can change places with one of the game's own. It has to be one `AtomicU64` and nothing else.
pub trait Kept {
    fn is_ours(now: u64) -> bool {
        ours(now)
    }
    /// What the other one needs to know (on or off, how many), or `None` as long as somebody has it or waits for it.
    fn rest(now: u64) -> Option<u32>;
    /// One that begins with that.
    fn with(rest: u32) -> u64;
}

/// Stays on until it is turned off, for all who wait (a manual reset event).
#[repr(transparent)]
pub struct Signal(AtomicU64);

impl Signal {
    const ON: u64 = 1;
    /// Somebody sleeps.
    const WAITED: u64 = 2;
    /// The rest counts how often it was turned on. Whoever waited at that moment may go on, even if it is turned off
    /// again before they are awake.
    const TURN: u64 = 4;

    pub fn new(on: bool) -> Self {
        // Every signal starts at another count, so that a thread that wakes up late can't mistake a new one, in the place
        // of the one it waited for, for the old one.
        static NEXT: AtomicU32 = AtomicU32::new(0);
        Self(AtomicU64::new(MARK | u64::from(NEXT.fetch_add(0x9E37_79B4, Relaxed) & !3) | u64::from(on)))
    }

    pub fn turn_on(&self) -> Option<()> {
        let mut now = self.0.load(Relaxed);
        loop {
            if !ours(now) {
                return None;
            }
            // Writes also if it is on already: whoever turns it off after this must see what was done before.
            let next = if now & Self::ON != 0 { now } else { MARK | (now + Self::TURN) & LOW & !Self::WAITED | Self::ON };
            match self.0.compare_exchange_weak(now, next, SeqCst, Relaxed) {
                Ok(_) => break,
                Err(other) => now = other,
            }
        }
        // From here on the signal may be gone, if the one who waited threw it away.
        if now & (Self::ON | Self::WAITED) == Self::WAITED {
            wake_all(&self.0);
        }
        Some(())
    }

    pub fn turn_off(&self) -> Option<()> {
        // What else can stand here has nothing in its lowest bit, so this doesn't change it.
        ours(self.0.fetch_and(!Self::ON, SeqCst)).then_some(())
    }

    pub fn is_on(&self) -> Option<bool> {
        let now = self.0.load(Acquire);
        ours(now).then_some(now & Self::ON != 0)
    }

    /// False if the time was over first.
    pub fn wait(&self, until: Until) -> Option<bool> {
        let mut now = self.0.load(Acquire);
        let turn = now & !(Self::ON | Self::WAITED);
        let mut waited = false;
        loop {
            if !ours(now) {
                // It stays ours while somebody waits. So if this thread did, it was turned on meanwhile.
                return waited.then_some(true);
            }
            if now & Self::ON != 0 || now & !Self::WAITED != turn {
                return Some(true);
            }
            if until.over() {
                return Some(false);
            }
            if now & Self::WAITED == 0
                && let Err(other) = self.0.compare_exchange(now, now | Self::WAITED, SeqCst, Acquire)
            {
                now = other;
                continue;
            }
            waited = true;
            while_it_is(&self.0, (now | Self::WAITED) as u32, until);
            now = self.0.load(Acquire);
        }
    }
}

impl Kept for Signal {
    fn rest(now: u64) -> Option<u32> {
        (ours(now) && now & Self::WAITED == 0).then_some((now & Self::ON) as u32)
    }

    fn with(rest: u32) -> u64 {
        Self::new(rest != 0).0.into_inner()
    }
}

/// Lets one thread through for each time it is turned on (an auto reset event).
#[repr(transparent)]
pub struct Gate(AtomicU64);

impl Gate {
    const ON: u64 = 1 << 31;
    /// Threads that wait and weren't let through yet.
    const WAITS: u64 = 1;
    const WAITING: u64 = 0x7FFF;
    /// How many of those that slept may go.
    const PASS: u64 = 1 << 16;
    const PASSES: u64 = 0x7FFF << 16;

    pub fn new(on: bool) -> Self {
        Self(AtomicU64::new(Self::with(on.into())))
    }

    pub fn turn_on(&self) -> Option<()> {
        let mut now = self.0.load(Relaxed);
        loop {
            if !ours(now) {
                return None;
            }
            let next = if now & Self::WAITING != 0 { now - Self::WAITS + Self::PASS } else { now | Self::ON };
            match self.0.compare_exchange_weak(now, next, SeqCst, Relaxed) {
                Ok(_) => break,
                Err(other) => now = other,
            }
        }
        if now & Self::WAITING != 0 {
            wake_one(&self.0);
        }
        Some(())
    }

    pub fn try_pass(&self) -> Option<bool> {
        let mut now = self.0.load(Relaxed);
        loop {
            if !ours(now) {
                return None;
            }
            if now & Self::ON == 0 {
                return Some(false);
            }
            match self.0.compare_exchange_weak(now, now & !Self::ON, SeqCst, Relaxed) {
                Ok(_) => return Some(true),
                Err(other) => now = other,
            }
        }
    }

    pub fn wait(&self, until: Until) -> Option<bool> {
        let mut now = self.0.load(Relaxed);
        loop {
            if !ours(now) {
                return None;
            }
            let next = if now & Self::ON != 0 { now & !Self::ON } else { now + Self::WAITS };
            match self.0.compare_exchange_weak(now, next, SeqCst, Relaxed) {
                Ok(_) => break,
                Err(other) => now = other,
            }
        }
        if now & Self::ON != 0 {
            return Some(true);
        }
        // From here on it is counted, and stays ours.
        now = self.0.load(Acquire);
        loop {
            let over = now & Self::PASSES == 0 && until.over();
            let next = if now & Self::PASSES != 0 {
                now - Self::PASS
            } else if over {
                now - Self::WAITS
            } else {
                while_it_is(&self.0, now as u32, until);
                now = self.0.load(Acquire);
                continue;
            };
            match self.0.compare_exchange_weak(now, next, SeqCst, Acquire) {
                Ok(_) => return Some(!over),
                Err(other) => now = other,
            }
        }
    }
}

impl Kept for Gate {
    fn rest(now: u64) -> Option<u32> {
        (ours(now) && now & (Self::WAITING | Self::PASSES) == 0).then_some(u32::from(now & Self::ON != 0))
    }

    fn with(rest: u32) -> u64 {
        if rest != 0 { MARK | Self::ON } else { MARK }
    }
}

/// Counts, and makes threads wait at 0.
#[repr(transparent)]
pub struct Semaphore(AtomicU64);

impl Semaphore {
    const WAITED: u64 = 1 << 31;
    const COUNT: u64 = Self::WAITED - 1;

    pub fn new(count: u32) -> Self {
        Self(AtomicU64::new(Self::with(count)))
    }

    /// False, and nothing changes, if there would be more than `most`.
    pub fn give(&self, count: u32, most: u32) -> Option<bool> {
        let mut now = self.0.load(Relaxed);
        loop {
            if !ours(now) {
                return None;
            }
            let all = (now & Self::COUNT) + u64::from(count);
            if all > u64::from(most).min(Self::COUNT) || count == 0 {
                return Some(false);
            }
            match self.0.compare_exchange_weak(now, MARK | all, SeqCst, Relaxed) {
                Ok(_) => break,
                Err(other) => now = other,
            }
        }
        if now & Self::WAITED != 0 {
            wake_all(&self.0);
        }
        Some(true)
    }

    pub fn try_take(&self) -> Option<bool> {
        let mut now = self.0.load(Relaxed);
        loop {
            if !ours(now) {
                return None;
            }
            if now & Self::COUNT == 0 {
                return Some(false);
            }
            match self.0.compare_exchange_weak(now, now - 1, SeqCst, Relaxed) {
                Ok(_) => return Some(true),
                Err(other) => now = other,
            }
        }
    }

    pub fn take(&self, until: Until) -> Option<bool> {
        loop {
            if self.try_take()? {
                return Some(true);
            }
            if until.over() {
                return Some(false);
            }
            let waited = MARK | Self::WAITED;
            if self.0.compare_exchange(MARK, waited, SeqCst, Relaxed).map_or_else(|now| now == waited, |_| true) {
                while_it_is(&self.0, waited as u32, until);
            }
        }
    }
}

impl Kept for Semaphore {
    fn rest(now: u64) -> Option<u32> {
        (ours(now) && now & Self::WAITED == 0).then_some((now & Self::COUNT) as u32)
    }

    fn with(rest: u32) -> u64 {
        MARK | u64::from(rest) & Self::COUNT
    }
}

/// Many readers or one writer. A reader never waits for a writer that only waits itself, so a thread may read twice.
#[repr(transparent)]
pub struct ReadWrite(AtomicU64);

impl ReadWrite {
    const WRITES: u64 = 1 << 31;
    const WAITED: u64 = 1 << 30;
    const READERS: u64 = Self::WAITED - 1;

    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self(AtomicU64::new(MARK))
    }

    /// Takes it as soon as nothing of `blocked` is there. False if the time was over first.
    fn take(&self, blocked: u64, add: u64, until: Option<Until>) -> Option<bool> {
        let mut now = self.0.load(Relaxed);
        loop {
            if !ours(now) {
                return None;
            }
            if now & blocked == 0 {
                match self.0.compare_exchange_weak(now, now + add, Acquire, Relaxed) {
                    Ok(_) => return Some(true),
                    Err(other) => now = other,
                }
                continue;
            }
            let Some(until) = until else { return Some(false) };
            if until.over() {
                return Some(false);
            }
            if now & Self::WAITED == 0
                && let Err(other) = self.0.compare_exchange(now, now | Self::WAITED, AcqRel, Relaxed)
            {
                now = other;
                continue;
            }
            while_it_is(&self.0, (now | Self::WAITED) as u32, until);
            now = self.0.load(Relaxed);
        }
    }

    pub fn read(&self, until: Until) -> Option<bool> {
        self.take(Self::WRITES, 1, Some(until))
    }

    pub fn try_read(&self) -> Option<bool> {
        self.take(Self::WRITES, 1, None)
    }

    pub fn write(&self, until: Until) -> Option<bool> {
        self.take(Self::WRITES | Self::READERS, Self::WRITES, Some(until))
    }

    pub fn try_write(&self) -> Option<bool> {
        self.take(Self::WRITES | Self::READERS, Self::WRITES, None)
    }

    /// Both only for one who has it, so it is ours.
    pub fn end_read(&self) {
        let before = self.0.fetch_sub(1, Release);
        // The last one: whoever writes next may be asleep.
        if before & Self::READERS == 1 && before & Self::WAITED != 0 && self.0.fetch_and(!Self::WAITED, Relaxed) & Self::WAITED != 0 {
            wake_all(&self.0);
        }
    }

    pub fn end_write(&self) {
        if self.0.fetch_and(!(Self::WRITES | Self::WAITED), Release) & Self::WAITED != 0 {
            wake_all(&self.0);
        }
    }
}

impl Kept for ReadWrite {
    fn rest(now: u64) -> Option<u32> {
        (now == MARK).then_some(0)
    }

    fn with(_: u32) -> u64 {
        MARK
    }
}

/// One thread at a time, which may take it several times. The lower half is the number of its owner, and the middle 16 bits
/// count how often the owner took it on top.
#[repr(transparent)]
pub struct Mutex(AtomicU64);

impl Mutex {
    const MARK: u64 = 0x5300 << 48;
    /// In the owner's number, which is a multiple of 4.
    const WAITED: u64 = 1;
    const OWNER: u64 = LOW - Self::WAITED;
    const AGAIN: u64 = 1 << 32;
    const AGAINS: u64 = 0xFFFF << 32;

    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self(AtomicU64::new(Self::MARK))
    }

    pub fn try_lock(&self) -> Option<bool> {
        let me = u64::from(thread());
        let now = self.0.load(Relaxed);
        if !Self::is_ours(now) {
            return None;
        }
        if now & Self::OWNER == me {
            self.0.fetch_add(Self::AGAIN, Relaxed);
            return Some(true);
        }
        match self.0.compare_exchange(Self::MARK, Self::MARK | me, Acquire, Relaxed) {
            Ok(_) => Some(true),
            Err(now) => Self::is_ours(now).then_some(false),
        }
    }

    pub fn lock(&self, until: Until) -> Option<bool> {
        if self.try_lock()? {
            return Some(true);
        }
        let me = u64::from(thread());
        let mut slept = false;
        loop {
            let now = self.0.load(Relaxed);
            if !Self::is_ours(now) {
                // Others who slept have been woken with this one, see `lend`.
                return None;
            }
            if now & Self::OWNER == 0 {
                // Others may still sleep, so the next unlock has to wake.
                if self.0.compare_exchange(now, Self::MARK | me | Self::WAITED, Acquire, Relaxed).is_ok() {
                    return Some(true);
                }
                continue;
            }
            if until.over() {
                // The unlock may have woken this thread, just as it gave up. Then it is the turn of the next.
                if slept {
                    wake_one(&self.0);
                }
                return Some(false);
            }
            if now & Self::WAITED != 0 || self.0.compare_exchange(now, now | Self::WAITED, Relaxed, Relaxed).is_ok() {
                while_it_is(&self.0, (now | Self::WAITED) as u32, until);
                slept = true;
            }
        }
    }

    /// False if another thread has it.
    pub fn unlock(&self) -> Option<bool> {
        let now = self.0.load(Relaxed);
        if !Self::is_ours(now) {
            return None;
        }
        if now & Self::OWNER != u64::from(thread()) {
            return Some(false);
        }
        if now & Self::AGAINS != 0 {
            self.0.fetch_sub(Self::AGAIN, Relaxed);
        } else if self.0.fetch_and(!LOW, Release) & Self::WAITED != 0 {
            wake_one(&self.0);
        }
        Some(true)
    }
}

impl Kept for Mutex {
    fn is_ours(now: u64) -> bool {
        now >> 48 == Self::MARK >> 48
    }

    fn rest(now: u64) -> Option<u32> {
        (now == Self::MARK).then_some(0)
    }

    fn with(_: u32) -> u64 {
        Self::MARK
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::UnsafeCell,
        sync::{Arc, atomic::AtomicUsize},
        thread as threads,
        time::{Duration, Instant},
    };

    use super::*;

    fn soon() -> Until {
        Until::from_micros(20_000)
    }

    #[test]
    fn signal_basics() {
        let s = Signal::new(false);
        assert!(s.is_on() == Some(false) && s.wait(Until::from_micros(0)) == Some(false));
        let start = Instant::now();
        assert_eq!(s.wait(soon()), Some(false));
        assert!(start.elapsed() >= Duration::from_millis(20));
        assert!(s.turn_on().is_some() && s.is_on() == Some(true) && s.wait(Until::Never) == Some(true));
        assert!(s.turn_off().is_some() && s.is_on() == Some(false));
        assert_eq!(Signal::new(true).is_on(), Some(true));
    }

    /// A signal that is turned off right after it was turned on still lets everybody go who waited.
    #[test]
    fn signal_pulse_frees_all() {
        for _ in 0..300 {
            let (s, asleep) = (Arc::new(Signal::new(false)), Arc::new(AtomicUsize::new(0)));
            let waiting: Vec<_> = (0..4)
                .map(|_| {
                    let (s, asleep) = (s.clone(), asleep.clone());
                    threads::spawn(move || {
                        asleep.fetch_add(1, SeqCst);
                        s.wait(Until::from_micros(2_000_000)).unwrap()
                    })
                })
                .collect();
            while asleep.load(SeqCst) < 4 || s.0.load(SeqCst) & Signal::WAITED == 0 {
                threads::yield_now();
            }
            threads::sleep(Duration::from_micros(300));
            s.turn_on().unwrap();
            s.turn_off().unwrap();
            assert!(waiting.into_iter().all(|t| t.join().unwrap()));
        }
    }

    /// Two threads that hand over to each other, as the engine's workers do.
    #[test]
    fn signal_ping_pong() {
        let s: Arc<[Signal; 2]> = Arc::new([Signal::new(false), Signal::new(false)]);
        let count = Arc::new(AtomicUsize::new(0));
        let run = |me: usize| {
            let (s, count) = (s.clone(), count.clone());
            threads::spawn(move || {
                for i in 0..100_000 {
                    if me == 0 {
                        s[1].turn_on().unwrap();
                    }
                    assert!(s[me].wait(Until::from_micros(5_000_000)).unwrap());
                    s[me].turn_off().unwrap();
                    if me == 1 {
                        count.store(i, Relaxed);
                        s[0].turn_on().unwrap();
                    } else {
                        assert_eq!(count.load(Relaxed), i);
                    }
                }
            })
        };
        let (a, b) = (run(0), run(1));
        a.join().unwrap();
        b.join().unwrap();
    }

    /// The one who waits throws the signal away and puts a new one in the same place.
    #[test]
    fn signal_can_be_thrown_away() {
        struct Place(UnsafeCell<Signal>);
        // SAFETY: only touched through the signal's own atomics.
        unsafe impl Sync for Place {}
        let place = Arc::new(Place(UnsafeCell::new(Signal::new(false))));
        let (turn, stop) = (Arc::new(AtomicUsize::new(0)), 50_000);
        let other = {
            let (place, turn) = (place.clone(), turn.clone());
            threads::spawn(move || {
                for i in 0..stop {
                    while turn.load(Acquire) <= i {
                        std::hint::spin_loop();
                    }
                    // SAFETY: the waiter keeps the place.
                    unsafe { (*place.0.get()).turn_on().unwrap() };
                }
            })
        };
        for i in 0..stop {
            turn.store(i + 1, Release);
            // SAFETY: as above.
            unsafe {
                assert!((*place.0.get()).wait(Until::from_micros(5_000_000)).unwrap(), "{i}");
                (*place.0.get()).0.store(Signal::new(false).0.into_inner(), SeqCst);
            }
        }
        other.join().unwrap();
    }

    #[test]
    fn gate_lets_one_through_each_time() {
        let g = Arc::new(Gate::new(true));
        assert!(g.try_pass() == Some(true) && g.try_pass() == Some(false) && g.wait(soon()) == Some(false));
        assert!(g.turn_on().is_some() && g.turn_on().is_some());
        assert!(g.wait(Until::Never) == Some(true) && g.wait(Until::from_micros(1000)) == Some(false));
        assert_eq!(g.0.load(SeqCst), MARK);
        let through = Arc::new(AtomicUsize::new(0));
        let waiting: Vec<_> = (0..6)
            .map(|_| {
                let (g, through) = (g.clone(), through.clone());
                threads::spawn(move || {
                    for _ in 0..20_000 {
                        assert!(g.wait(Until::from_micros(5_000_000)).unwrap());
                        through.fetch_add(1, SeqCst);
                    }
                })
            })
            .collect();
        for _ in 0..120_000 {
            // Twice without anybody waiting would only count once, so wait for one.
            while g.0.load(SeqCst) & Gate::WAITING == 0 {
                threads::yield_now();
            }
            g.turn_on().unwrap();
        }
        waiting.into_iter().for_each(|t| t.join().unwrap());
        assert_eq!((through.load(SeqCst), g.0.load(SeqCst)), (120_000, MARK));
    }

    #[test]
    fn semaphore_counts() {
        let s = Arc::new(Semaphore::new(1));
        assert!(s.take(Until::Never).unwrap() && !s.take(soon()).unwrap());
        assert!(!s.give(3, 2).unwrap() && s.give(2, 2).unwrap() && s.try_take().unwrap() && s.try_take().unwrap() && !s.try_take().unwrap());
        let takers: Vec<_> = (0..6)
            .map(|_| {
                let s = s.clone();
                threads::spawn(move || (0..20_000).for_each(|_| assert!(s.take(Until::from_micros(5_000_000)).unwrap())))
            })
            .collect();
        (0..60_000).for_each(|_| assert!(s.give(2, 1 << 20).unwrap()));
        takers.into_iter().for_each(|t| t.join().unwrap());
        assert_eq!(s.0.load(SeqCst) & !Semaphore::WAITED, MARK);
    }

    struct Shared<L>(L, UnsafeCell<[usize; 2]>);
    // SAFETY: the lock under test guards the numbers.
    unsafe impl<L> Sync for Shared<L> {}
    // SAFETY: as above.
    unsafe impl<L> Send for Shared<L> {}

    #[test]
    fn readers_and_writers() {
        let l = Arc::new(Shared(ReadWrite::new(), UnsafeCell::new([0; 2])));
        assert!(l.0.read(Until::Never).unwrap() && l.0.try_read().unwrap() && !l.0.try_write().unwrap() && !l.0.write(soon()).unwrap());
        l.0.end_read();
        assert!(!l.0.try_write().unwrap());
        l.0.end_read();
        assert!(l.0.try_write().unwrap() && !l.0.try_read().unwrap() && !l.0.read(soon()).unwrap());
        l.0.end_write();
        let all: Vec<_> = (0..8)
            .map(|n| {
                let l = l.clone();
                threads::spawn(move || {
                    for i in 0..40_000 {
                        if (i + n) % 4 == 0 {
                            assert!(l.0.write(Until::from_micros(5_000_000)).unwrap());
                            // SAFETY: nobody else is in.
                            let both = unsafe { &mut *l.1.get() };
                            both[0] += 1;
                            both[1] += 1;
                            l.0.end_write();
                        } else {
                            assert!(l.0.read(Until::from_micros(5_000_000)).unwrap());
                            // SAFETY: only readers are in.
                            let both = unsafe { l.1.get().read_volatile() };
                            assert_eq!(both[0], both[1]);
                            l.0.end_read();
                        }
                    }
                })
            })
            .collect();
        all.into_iter().for_each(|t| t.join().unwrap());
        // SAFETY: all are done.
        assert_eq!(unsafe { *l.1.get() }, [80_000; 2]);
        assert_eq!(l.0.0.load(SeqCst) & !ReadWrite::WAITED, MARK);
    }

    #[test]
    fn mutex_of_one_thread() {
        let l = Arc::new(Shared(Mutex::new(), UnsafeCell::new([0; 2])));
        assert!(l.0.lock(Until::Never).unwrap() && l.0.try_lock().unwrap());
        let other = l.clone();
        threads::spawn(move || assert!([other.0.try_lock(), other.0.lock(soon()), other.0.unlock()] == [Some(false); 3])).join().unwrap();
        assert!(l.0.unlock().unwrap() && l.0.unlock().unwrap() && !l.0.unlock().unwrap());
        assert_eq!(l.0.0.load(SeqCst), Mutex::MARK);
        let all: Vec<_> = (0..8)
            .map(|_| {
                let l = l.clone();
                threads::spawn(move || {
                    for i in 0..40_000 {
                        assert!(l.0.lock(Until::from_micros(5_000_000)).unwrap());
                        if i % 3 == 0 {
                            assert!(l.0.lock(Until::Never).unwrap() && l.0.unlock().unwrap());
                        }
                        // SAFETY: nobody else is in.
                        unsafe { (*l.1.get())[0] += 1 };
                        assert!(l.0.unlock().unwrap());
                    }
                })
            })
            .collect();
        all.into_iter().for_each(|t| t.join().unwrap());
        // SAFETY: all are done.
        assert_eq!(unsafe { (*l.1.get())[0] }, 320_000);
        assert_eq!(l.0.0.load(SeqCst), Mutex::MARK);
    }
}
