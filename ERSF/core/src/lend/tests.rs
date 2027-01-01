//! The game's own are played by objects that behave like those of Windows, and that notice when somebody uses one that is
//! closed. Several threads work with each while another one switches back and forth all the time.
use std::{
    cell::UnsafeCell,
    marker::PhantomData,
    sync::{Arc, Condvar, atomic::AtomicUsize},
    thread as threads,
    time::{Duration, Instant},
};

use super::*;
use crate::{
    signal::{self, Gate, ReadWrite, Semaphore, Signal},
    sleep::Wait,
};

/// What a handle stands for.
#[derive(Default)]
struct Kernel {
    closed: bool,
    count: u32,
    /// How often it was turned on, for those who wait.
    turns: u64,
    owner: u32,
    again: u32,
}
type Handle = (Mutex<Kernel>, Condvar);

/// All there ever were: never freed, so that a late use is seen. Like a handle, the number has nothing in its upper half.
static HANDLES: Mutex<Vec<&'static Handle>> = Mutex::new(Vec::new());

fn open(count: u32) -> u64 {
    let mut all = HANDLES.lock().unwrap();
    all.push(Box::leak(Box::new((Mutex::new(Kernel { count, ..Kernel::default() }), Condvar::new()))));
    all.len() as u64 * 4
}

fn find(handle: u64) -> &'static Handle {
    HANDLES.lock().unwrap()[(handle / 4 - 1) as usize]
}

fn with<R>(handle: u64, f: impl FnOnce(&mut Kernel, &Condvar) -> R) -> R {
    let (kernel, changed) = find(handle);
    let mut kernel = kernel.lock().unwrap();
    assert!(!kernel.closed, "used after it was closed");
    f(&mut kernel, changed)
}

fn wait_for(handle: u64, time: i32, mut ready: impl FnMut(&mut Kernel, u64) -> bool) -> bool {
    let (kernel, changed) = find(handle);
    let end = Instant::now() + Duration::from_micros(if time < 0 { 60_000_000 } else { time as u64 });
    let mut kernel = kernel.lock().unwrap();
    assert!(!kernel.closed, "waited for after it was closed");
    let turns = kernel.turns;
    loop {
        if ready(&mut kernel, turns) {
            return true;
        }
        let Some(left) = end.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) else { return false };
        kernel = changed.wait_timeout(kernel, left).unwrap().0;
    }
}

unsafe fn handle(place: *const u64) -> u64 {
    unsafe { place.add(1).read() }
}

macro_rules! class {
    ($name:ident, $ours:ty, $rest:expr) => {
        struct $name;
        impl Class for $name {
            type Ours = $ours;
            const WORDS: usize = 2;
            unsafe fn make(place: *mut u64, _: *const u64, rest: u32) {
                unsafe { place.add(1).write(open(rest)) };
            }
            unsafe fn close(place: *mut u64) {
                with(unsafe { handle(place) }, |k, _| k.closed = true);
            }
            unsafe fn rest(place: *mut u64) -> Option<u32> {
                with(unsafe { handle(place) }, $rest)
            }
        }
    };
}
class!(Signals, Signal, |k, _| Some(k.count));
class!(Gates, Gate, |k, _| Some(k.count));
class!(Semaphores, Semaphore, |k, _| Some(k.count));
class!(Locks, ReadWrite, |k, _| (k.count == 0).then_some(0));
class!(Mutexes, signal::Mutex, |k, _| (k.owner == 0).then_some(0));

/// An object of the game, and two numbers that it guards.
struct Thing<C>(UnsafeCell<[u64; WORDS]>, UnsafeCell<[usize; 2]>, PhantomData<C>);
// SAFETY: only touched through the functions under test, and the numbers under the lock that is tested.
unsafe impl<C> Sync for Thing<C> {}
// SAFETY: as above.
unsafe impl<C> Send for Thing<C> {}

const LONG: i32 = 20_000_000;

impl<C: Class> Thing<C> {
    fn new(rest: u32) -> Arc<Self> {
        let thing = Self(UnsafeCell::new([0; WORDS]), UnsafeCell::new([0; 2]), PhantomData);
        unsafe { begin::<C>(thing.at(), rest) };
        Arc::new(thing)
    }
    /// As one that was there before the mod.
    fn old(rest: u32) -> Arc<Self> {
        let thing = Self(UnsafeCell::new([0; WORDS]), UnsafeCell::new([0; 2]), PhantomData);
        unsafe { C::make(thing.at(), thing.at(), rest) };
        Arc::new(thing)
    }
    fn at(&self) -> *mut u64 {
        self.0.get().cast()
    }
    fn ask<R>(&self, ours: impl Fn(&C::Ours) -> Option<R>, theirs: impl Fn(u64) -> R) -> R {
        unsafe { ask::<C, R>(self.at(), ours, |place| theirs(handle(place))) }
    }
    fn is_lent(&self) -> bool {
        lent(unsafe { place(self.at()) }.load(SeqCst)).is_some()
    }
}

impl Thing<Signals> {
    fn set(&self, on: bool) {
        let theirs = |k: &mut Kernel, changed: &Condvar| {
            k.count = on.into();
            if on {
                k.turns += 1;
                changed.notify_all();
            }
        };
        self.ask(|s| if on { s.turn_on() } else { s.turn_off() }, |h| with(h, theirs))
    }
    fn wait(&self, time: i32) -> bool {
        let wait = Wait::new(time);
        self.ask(|s| s.wait(wait.until()), |h| wait_for(h, wait.micros(), |k, turns| k.count != 0 || k.turns != turns))
    }
}

impl Thing<Gates> {
    fn set(&self) {
        let theirs = |k: &mut Kernel, changed: &Condvar| {
            k.count = 1;
            changed.notify_one();
        };
        self.ask(Gate::turn_on, |h| with(h, theirs))
    }
    fn wait(&self, time: i32) -> bool {
        let wait = Wait::new(time);
        self.ask(|g| g.wait(wait.until()), |h| wait_for(h, wait.micros(), |k, _| std::mem::take(&mut k.count) != 0))
    }
}

impl Thing<Semaphores> {
    fn give(&self, n: u32) -> bool {
        let theirs = |k: &mut Kernel, changed: &Condvar| {
            k.count += n;
            changed.notify_all();
            true
        };
        self.ask(|s| s.give(n, 1 << 20), |h| with(h, theirs))
    }
    fn take(&self, time: i32) -> bool {
        let wait = Wait::new(time);
        let less = |k: &mut Kernel, _| k.count.checked_sub(1).map(|n| k.count = n).is_some();
        self.ask(|s| s.take(wait.until()), |h| wait_for(h, wait.micros(), less))
    }
}

/// More than there are readers, for the one who writes.
const WRITER: u32 = 1 << 20;

impl Thing<Locks> {
    fn read(&self, time: i32) -> bool {
        let wait = Wait::new(time);
        let add = |k: &mut Kernel, _| (k.count < WRITER).then(|| k.count += 1).is_some();
        self.ask(|l| l.read(wait.until()), |h| wait_for(h, wait.micros(), add))
    }
    fn write(&self, time: i32) -> bool {
        let wait = Wait::new(time);
        let add = |k: &mut Kernel, _| (k.count == 0).then(|| k.count = WRITER).is_some();
        self.ask(|l| l.write(wait.until()), |h| wait_for(h, wait.micros(), add))
    }
    fn end(&self, wrote: bool) {
        let ours = |l: &ReadWrite| {
            if wrote { l.end_write() } else { l.end_read() };
            Some(())
        };
        let theirs = |k: &mut Kernel, changed: &Condvar| {
            k.count -= if wrote { WRITER } else { 1 };
            changed.notify_all();
        };
        self.ask(ours, |h| with(h, theirs))
    }
}

impl Thing<Mutexes> {
    fn lock(&self, time: i32) -> bool {
        let (wait, me) = (Wait::new(time), thread());
        let mine = |k: &mut Kernel, _| {
            let free = k.owner == 0 || k.owner == me;
            if free {
                k.again += 1;
                k.owner = me;
            }
            free
        };
        self.ask(|m| m.lock(wait.until()), |h| wait_for(h, wait.micros(), mine))
    }
    fn unlock(&self) -> bool {
        let theirs = |k: &mut Kernel, changed: &Condvar| {
            if k.owner != thread() {
                return false;
            }
            k.again -= 1;
            if k.again == 0 {
                k.owner = 0;
                changed.notify_one();
            }
            true
        };
        self.ask(signal::Mutex::unlock, |h| with(h, theirs))
    }
}

/// The switch is one for all, so these tests take turns.
static TURN: Mutex<()> = Mutex::new(());

fn my_turn() -> std::sync::MutexGuard<'static, ()> {
    let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    lend_all(false);
    ADOPTS.store(false, SeqCst);
    settle();
    nobody_is_inside();
    turn
}

/// Runs `work` in `n` threads and switches until they are done. Says how often.
fn while_it_switches(n: usize, work: impl Fn(usize) + Sync) -> usize {
    struct Ended<'a>(&'a AtomicUsize);
    impl Drop for Ended<'_> {
        fn drop(&mut self) {
            self.0.fetch_add(1, SeqCst);
        }
    }
    let (done, mut times) = (AtomicUsize::new(0), 0);
    threads::scope(|s| {
        for i in 0..n {
            let (done, work) = (&done, &work);
            s.spawn(move || {
                let _end = Ended(done);
                work(i);
            });
        }
        while done.load(SeqCst) < n {
            lend_all(times % 2 == 0);
            times += 1;
            threads::sleep(Duration::from_micros([20, 100, 400, 50][times / 2 % 4]));
        }
    });
    lend_all(false);
    times
}

#[test]
fn each_goes_over_and_back() {
    let _turn = my_turn();
    let (s, g, n) = (Thing::<Signals>::new(1), Thing::<Gates>::new(1), Thing::<Semaphores>::new(3));
    let (l, m) = (Thing::<Locks>::new(0), Thing::<Mutexes>::new(0));
    assert!(s.wait(1) && !s.is_lent());
    assert!(l.read(1) && m.lock(1) && m.lock(1));
    lend_all(true);
    // What is free goes over at the next call, and keeps what it was.
    assert!(s.wait(1) && s.is_lent());
    assert!(g.wait(1000) && g.is_lent() && !g.wait(1000));
    assert!(n.take(1) && n.is_lent() && n.take(1) && n.take(1) && !n.take(1000));
    // What somebody has stays until it is free.
    assert!(l.read(1) && !l.is_lent() && m.lock(1) && !m.is_lent());
    l.end(false);
    l.end(false);
    assert!(!l.is_lent() && m.unlock() && m.unlock() && m.unlock() && !m.is_lent());
    assert!(l.write(1) && l.is_lent() && m.lock(1) && m.is_lent());
    n.give(2);
    s.set(false);
    g.set();
    // New ones are the game's own.
    let fresh = Thing::<Signals>::new(0);
    assert!(fresh.is_lent() && !fresh.wait(1000));
    lend_all(false);
    assert!(!s.wait(1000) && !s.is_lent() && g.wait(1000) && !g.is_lent() && !g.wait(1000));
    assert!(n.take(1) && !n.is_lent() && n.take(1) && !n.take(1000));
    assert!(!l.read(1000) && l.is_lent() && m.lock(1) && m.is_lent() && m.unlock() && m.unlock());
    l.end(true);
    assert!(l.is_lent() && l.read(1) && !l.is_lent() && m.lock(1) && !m.is_lent());
    assert!(m.unlock() && !m.unlock());
    assert!(!fresh.wait(1000) && !fresh.is_lent());
}

#[test]
fn old_ones_are_taken_over() {
    let _turn = my_turn();
    let (s, m) = (Thing::<Signals>::old(1), Thing::<Mutexes>::old(0));
    assert!(m.lock(1));
    assert!(s.wait(1) && !s.is_lent() && !Signal::is_ours(unsafe { place(s.at()) }.load(SeqCst)));
    adopt_all();
    assert!(s.wait(1) && s.is_lent());
    settle();
    assert!(s.wait(1) && Signal::is_ours(unsafe { place(s.at()) }.load(SeqCst)));
    assert!(m.lock(1) && m.is_lent() && m.unlock() && m.unlock() && !m.unlock() && !m.is_lent());
}

/// A thread has been waiting for an old signal since before the mod came, in the game's own function.
#[test]
fn whoever_was_inside_is_reached() {
    let _turn = my_turn();
    let (s, l) = (Thing::<Signals>::old(0), Thing::<Locks>::old(0));
    let (number, back) = (AtomicU32::new(0), AtomicU32::new(0));
    let is_ours = || Signal::is_ours(unsafe { place(s.at()) }.load(SeqCst));
    threads::scope(|t| {
        t.spawn(|| {
            number.store(thread(), SeqCst);
            let handle = unsafe { handle(s.at()) };
            assert!(wait_for(handle, LONG, |k, _| k.count != 0));
            back.store(1, SeqCst);
            while back.load(SeqCst) == 1 {
                threads::yield_now();
            }
            // The next call is the proof that it is out.
            assert!(s.wait(1) && is_ours());
        });
        while number.load(SeqCst) == 0 {
            threads::yield_now();
        }
        threads::sleep(Duration::from_millis(20));
        assert!(is_inside(number.load(SeqCst), s.at() as usize, false) && is_inside(77, l.at() as usize, true) && inside() == 2);
        adopt_all();
        settle();
        assert!(!s.wait(1000) && s.is_lent());
        s.set(true);
        while back.load(SeqCst) == 0 {
            threads::yield_now();
        }
        assert!(s.wait(1) && s.is_lent());
        back.store(2, SeqCst);
    });
    assert!(is_ours() && inside() == 1);
    // The other one never changes.
    assert!(l.read(1) && !l.is_lent());
    l.end(false);
    assert!(l.write(1) && !l.is_lent() && !ReadWrite::is_ours(unsafe { place(l.at()) }.load(SeqCst)));
}

/// What is left of the time: whole milliseconds like the engine counts, and the first time exactly what the game said.
#[test]
fn waiting_goes_on_where_it_was() {
    let w = Wait::new(5500);
    assert_eq!((w.micros(), Wait::new(-1).micros(), Wait::new(0).micros()), (5500, -1, 0));
    assert!((1000..=5000).contains(&w.micros()));
    threads::sleep(Duration::from_millis(6));
    assert!(w.micros() == 1 && w.until().over());
    let never = Wait::new(-1);
    never.until();
    assert_eq!(never.micros(), -1);
}

#[test]
fn nobody_is_forgotten_when_signals_switch() {
    let _turn = my_turn();
    let (s, last) = ([Thing::<Signals>::new(0), Thing::<Signals>::new(0)], AtomicUsize::new(0));
    let times = while_it_switches(2, |me| {
        for i in 0..40_000 {
            if me == 0 {
                last.store(i, Relaxed);
                s[1].set(true);
            }
            assert!(s[me].wait(LONG), "{me} {i}");
            s[me].set(false);
            if me == 1 {
                assert_eq!(last.load(Relaxed), i);
                s[0].set(true);
            }
        }
    });
    assert!(times > 20);
}

/// All wait for one that is turned off again as soon as all have said that they are through.
#[test]
fn a_signal_reaches_everybody() {
    let _turn = my_turn();
    let (s, ready) = (Thing::<Signals>::new(0), Thing::<Semaphores>::new(0));
    while_it_switches(5, |me| {
        for _ in 0..4_000 {
            if me == 0 {
                (0..4).for_each(|_| assert!(ready.take(LONG)));
                s.set(true);
                (0..4).for_each(|_| assert!(ready.take(LONG)));
                s.set(false);
                (0..4).for_each(|_| assert!(ready.take(LONG)));
            } else {
                ready.give(1);
                assert!(s.wait(LONG));
                ready.give(1);
                while s.wait(1) {
                    threads::yield_now();
                }
                ready.give(1);
            }
        }
    });
}

/// The one who waits throws the signal away, and another one begins in the same place.
#[test]
fn signals_end_while_they_switch() {
    let _turn = my_turn();
    let (s, turn) = (Thing::<Signals>::new(0), AtomicUsize::new(0));
    while_it_switches(2, |me| {
        for i in 1..=40_000 {
            if me == 0 {
                while turn.load(SeqCst) < i {
                    std::hint::spin_loop();
                }
                s.set(true);
            } else {
                turn.store(i, SeqCst);
                assert!(s.wait(LONG), "{i}");
                // SAFETY: the other one doesn't touch the place before the next turn.
                unsafe {
                    assert!(end::<Signals>(s.at()));
                    begin::<Signals>(s.at(), 0);
                }
            }
        }
    });
}

#[test]
fn gates_let_as_many_through() {
    let _turn = my_turn();
    let (there, back) = (Thing::<Gates>::new(0), Thing::<Gates>::new(0));
    while_it_switches(2, |me| {
        for i in 0..40_000 {
            if me == 0 {
                there.set();
                assert!(back.wait(LONG), "{i}");
            } else {
                assert!(there.wait(LONG), "{i}");
                back.set();
            }
        }
    });
    assert!(!there.wait(1) && !back.wait(1));
}

#[test]
fn semaphores_lose_nothing() {
    let _turn = my_turn();
    let n = Thing::<Semaphores>::new(0);
    while_it_switches(6, |me| {
        for _ in 0..20_000 {
            assert!(if me < 2 { n.give(2) } else { n.take(LONG) });
        }
    });
    assert!(!n.take(1));
}

#[test]
fn locks_keep_others_out() {
    let _turn = my_turn();
    let l = Thing::<Locks>::new(0);
    let writes = |me: usize, i: usize| (i + me) % 4 == 0;
    while_it_switches(6, |me| {
        for i in 0..15_000 {
            let writes = writes(me, i);
            assert!(if writes { l.write(LONG) } else { l.read(LONG) });
            // SAFETY: under the lock.
            unsafe {
                if writes {
                    (*l.1.get())[0] += 1;
                    (*l.1.get())[1] += 1;
                }
                let both = l.1.get().read_volatile();
                assert_eq!(both[0], both[1]);
            }
            l.end(writes);
        }
    });
    // SAFETY: all are done.
    assert_eq!(unsafe { (*l.1.get())[0] }, (0..6).map(|me| (0..15_000).filter(|i| writes(me, *i)).count()).sum::<usize>());
}

#[test]
fn mutexes_keep_others_out() {
    let _turn = my_turn();
    let m = Thing::<Mutexes>::new(0);
    while_it_switches(6, |_| {
        for i in 0..15_000 {
            assert!(m.lock(LONG));
            if i % 3 == 0 {
                assert!(m.lock(LONG) && m.unlock());
            }
            // SAFETY: under the lock.
            unsafe { (*m.1.get())[0] += 1 };
            assert!(m.unlock());
        }
    });
    // SAFETY: all are done.
    assert_eq!(unsafe { (*m.1.get())[0] }, 90_000);
}
