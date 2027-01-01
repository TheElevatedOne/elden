//! Lets the game's own signals and locks stand in for ours, and ours for theirs, one by one and while others use them. So
//! the repair can be turned on and off at any time.
//!
//! An object of the game has one place for its handle. There is either one of ours (see `signal`), or the address of one of
//! the game's own that was made elsewhere and that the game's own functions work with, or still the handle that the game made
//! before the mod came. It changes at a call to the object, and only if nobody has it or waits for it at that moment.
//! Otherwise the next call will do.
use std::{
    alloc::{Layout, alloc_zeroed, handle_alloc_error},
    cell::{Cell, UnsafeCell},
    sync::{
        Mutex,
        atomic::{
            AtomicBool, AtomicU32, AtomicU64, AtomicUsize,
            Ordering::{Acquire, Relaxed, SeqCst},
        },
    },
};

use crate::{
    signal::Kept,
    sleep::{thread, wake_all},
};

/// One of the game's own, outside of its object. Its memory is never given back, so a late look at it does no harm.
#[repr(C, align(64))]
pub struct Lent {
    /// Function table, up to three handles and a number.
    object: UnsafeCell<[u64; WORDS]>,
    /// Calls of the game's functions that work with it right now, those that wait included.
    users: AtomicU32,
}
// SAFETY: the object is for the game's functions, which are made for many threads.
unsafe impl Sync for Lent {}

pub const WORDS: usize = 5;
/// Somebody takes it back: nobody may begin to use it.
const BUSY: u32 = 1 << 31;

/// In the upper 16 bits of the place. An address has nothing there.
const MARK: u64 = 0x534F << 48;
const ADDRESS: u64 = (1 << 48) - 1;

/// Whether new ones are the game's own, and ours turn into them.
static LENDS: AtomicBool = AtomicBool::new(false);
/// Whether those from before the mod are taken over.
static ADOPTS: AtomicBool = AtomicBool::new(false);
/// Whether ours may take the place of the game's own.
static SETTLED: AtomicBool = AtomicBool::new(true);

/// True: the game's own objects do the work. False: ours do.
pub fn lend_all(on: bool) {
    LENDS.store(on, SeqCst);
}

pub fn lends() -> bool {
    LENDS.load(Relaxed)
}

/// From now on those from before the mod change as well. Every call to them has to come through `enter` by then, and every thread that
/// is still inside of one of the game's functions has to be known, see `is_inside`.
///
/// Their handles stay as they are until `settle`. Call that when a thread that was about to turn something on has surely done so.
pub fn adopt_all() {
    SETTLED.store(false, SeqCst);
    ADOPTS.store(true, SeqCst);
}

pub fn settle() {
    SETTLED.store(true, SeqCst);
}

/// The threads that were inside of one of the game's functions when those were replaced: number and object. Somebody like that waits
/// for the handle itself, so the handle has to stay until the thread is out.
static INSIDE: [(AtomicU32, AtomicUsize); 1024] = [const { (AtomicU32::new(0), AtomicUsize::new(0)) }; 1024];
static INSIDES: AtomicUsize = AtomicUsize::new(0);
/// In place of the number: for as long as the game runs.
const ALWAYS: u32 = 1;

/// A thread is inside of one of the game's functions with this object, or may be. `stays`: that function looks at the object again after
/// it waited, so nothing about the object may ever change. False if there are too many.
///
/// Call it only while all other threads stand still. It doesn't allocate anything.
pub fn is_inside(thread: u32, object: usize, stays: bool) -> bool {
    let (n, number) = (INSIDES.load(Relaxed), if stays { ALWAYS } else { thread });
    if known().iter().any(|(who, what)| who.load(Relaxed) == number && what.load(Relaxed) == object) {
        return true;
    }
    let Some((who, what)) = INSIDE.get(n) else { return false };
    who.store(number, Relaxed);
    what.store(object, Relaxed);
    INSIDES.store(n + 1, SeqCst);
    true
}

fn known() -> &'static [(AtomicU32, AtomicUsize)] {
    &INSIDE[..INSIDES.load(SeqCst).min(INSIDE.len())]
}

/// Begins that list again.
pub fn nobody_is_inside() {
    INSIDES.store(0, SeqCst);
}

/// How many such threads are left.
pub fn inside() -> usize {
    known().iter().filter(|(_, what)| what.load(Relaxed) != 0).count()
}

/// This thread calls something, so it isn't inside of anything any more, and never will be again without being counted.
fn came_out() {
    thread_local!(static OUT: Cell<bool> = const { Cell::new(false) });
    if OUT.replace(true) {
        return;
    }
    let me = thread();
    known().iter().filter(|(who, _)| who.load(Relaxed) == me).for_each(|(_, what)| what.store(0, SeqCst));
}

/// Who may be inside with this object: nobody (`None`), somebody for now, or somebody for ever (true).
fn inside_with(object: usize) -> Option<bool> {
    let mut found = known().iter().filter(|(_, what)| what.load(SeqCst) == object).map(|(who, _)| who.load(Relaxed) == ALWAYS).peekable();
    found.peek()?;
    Some(found.any(|always| always))
}

/// One kind of signal or lock, with the game's own functions for it.
pub trait Class {
    type Ours: Kept;
    /// How many words of the object belong to it.
    const WORDS: usize;

    /// Makes one of the game's own at `place` that starts with `rest`, in the name of the object at `this`.
    ///
    /// # Safety
    /// Room for an object, and the object.
    unsafe fn make(place: *mut u64, this: *const u64, rest: u32);

    /// Ends it.
    ///
    /// # Safety
    /// One that `make` made or that was taken over, which nobody uses any more.
    unsafe fn close(place: *mut u64);

    /// What ours needs to know to go on from here, or `None` if somebody has it. Afterwards it is either as before or, with an
    /// answer, never used again.
    ///
    /// # Safety
    /// A living one, which nobody else calls meanwhile.
    unsafe fn rest(place: *mut u64) -> Option<u32>;
}

/// Who answers a call.
pub enum Way {
    Ours,
    /// The game's own functions, with this object in place of the one that they were called with.
    Lent(User),
    /// The game's own functions, as if the mod weren't there.
    Old,
}

/// As long as this is there, the object stays what it is.
pub struct User(&'static Lent);

impl User {
    pub fn object(&self) -> *mut u64 {
        self.0.object.get().cast()
    }
}

impl Drop for User {
    fn drop(&mut self) {
        self.0.users.fetch_sub(1, SeqCst);
    }
}

/// Memory for `Lent` that nobody needs now.
static SPARE: Mutex<Vec<&'static Lent>> = Mutex::new(Vec::new());
const AT_ONCE: usize = 256;

/// Threads sleep on the lower half of the place as long as it has a certain value: numbers with one of the two upper bits
/// and a small count. An address must never look like that.
fn looks_like_a_count(address: u64) -> bool {
    address & 0x3FFF_FFFF < 0x1_0000
}

fn spare() -> &'static Lent {
    let mut all = SPARE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(one) = all.pop() {
        return one;
    }
    let layout = Layout::array::<Lent>(AT_ONCE).expect("a small array");
    // SAFETY: all bytes 0 are a `Lent` that nobody uses, and the memory is never given back.
    let fresh: &'static [Lent] = unsafe {
        let memory = alloc_zeroed(layout);
        if memory.is_null() {
            handle_alloc_error(layout);
        }
        std::slice::from_raw_parts(memory.cast(), AT_ONCE)
    };
    all.extend(fresh.iter().filter(|one| !looks_like_a_count(&raw const **one as u64)));
    all.pop().expect("only a few are left out")
}

fn put_away(one: &'static Lent) {
    SPARE.lock().unwrap_or_else(|e| e.into_inner()).push(one);
}

/// The place for the handle.
///
/// # Safety
/// An object of the game, which lives at least as long as this is used.
unsafe fn place<'a>(this: *mut u64) -> &'a AtomicU64 {
    // SAFETY: as promised. All access to it is through this.
    unsafe { &*this.add(1).cast() }
}

fn lent(now: u64) -> Option<&'static Lent> {
    // SAFETY: only `spare` makes such addresses, and the memory stays.
    (now >> 48 == MARK >> 48).then(|| unsafe { &*((now & ADDRESS) as *const Lent) })
}

/// Who answers a call to the object at `this`.
///
/// # Safety
/// A living object of that class.
#[inline]
pub unsafe fn enter<C: Class>(this: *mut u64) -> Way {
    // SAFETY: as promised.
    unsafe {
        let at = place(this);
        let now = at.load(Acquire);
        if C::Ours::is_ours(now) && !LENDS.load(Relaxed) { Way::Ours } else { enter_slowly::<C>(this, at) }
    }
}

#[inline(never)]
unsafe fn enter_slowly<C: Class>(this: *mut u64, at: &AtomicU64) -> Way {
    if ADOPTS.load(SeqCst) {
        came_out();
    }
    loop {
        let now = at.load(SeqCst);
        // SAFETY of all: a living object, as promised to `enter`.
        if C::Ours::is_ours(now) {
            if LENDS.load(Relaxed) && unsafe { lend::<C>(this, at, now) } {
                continue;
            }
            return Way::Ours;
        }
        let Some(one) = lent(now) else {
            if ADOPTS.load(Relaxed) && unsafe { adopt::<C>(this, at, now) } {
                continue;
            }
            return Way::Old;
        };
        if !LENDS.load(Relaxed) && SETTLED.load(Relaxed) && unsafe { take_back::<C>(this, at, now, one) } {
            continue;
        }
        let user = User(one);
        if one.users.fetch_add(1, SeqCst) & BUSY == 0 && at.load(SeqCst) == now {
            return Way::Lent(user);
        }
        drop(user);
        std::thread::yield_now();
    }
}

/// Puts one of the game's own in the place of ours. False if it stays.
unsafe fn lend<C: Class>(this: *mut u64, at: &AtomicU64, now: u64) -> bool {
    let Some(rest) = C::Ours::rest(now) else { return false };
    let one = spare();
    // SAFETY: nobody else knows it yet.
    unsafe { C::make(one.object.get().cast(), this, rest) };
    if at.compare_exchange(now, MARK | one as *const Lent as u64, SeqCst, Relaxed).is_ok() {
        // Those who sleep on a mutex are not all known to it. They go on with the other one.
        wake_all(at);
        return true;
    }
    // SAFETY: still nobody else.
    unsafe { C::close(one.object.get().cast()) };
    put_away(one);
    false
}

/// Puts ours in the place of one of the game's own. False if it stays.
unsafe fn take_back<C: Class>(this: *mut u64, at: &AtomicU64, now: u64, one: &'static Lent) -> bool {
    if one.users.load(Relaxed) != 0 || one.users.compare_exchange(0, BUSY, SeqCst, Relaxed).is_err() {
        return false;
    }
    let object = one.object.get().cast();
    // Nobody is in the game's functions with it, and nobody gets there, except for those from before the mod. It can still have become
    // that of another object.
    let free = at.load(SeqCst) == now && inside_with(this as usize).is_none();
    // SAFETY: it is this object's, which is alive.
    let rest = if free { unsafe { C::rest(object) } } else { None };
    if let Some(rest) = rest {
        at.store(C::Ours::with(rest), SeqCst);
        // SAFETY: nobody can find it any more.
        unsafe { C::close(object) };
    }
    one.users.fetch_sub(BUSY, SeqCst);
    if rest.is_some() {
        put_away(one);
    }
    rest.is_some()
}

/// Takes over one from before the mod: its handle moves to where calls are counted. False if it stays.
unsafe fn adopt<C: Class>(this: *mut u64, at: &AtomicU64, now: u64) -> bool {
    if now == 0 || now >> 32 != 0 || inside_with(this as usize) == Some(true) {
        return false;
    }
    let one = spare();
    let object: *mut u64 = one.object.get().cast();
    // SAFETY: a living object of that size. Its other words only change within the game's functions, and nobody is in there with it who
    // looks at them.
    unsafe {
        (0..C::WORDS).for_each(|i| object.add(i).write(this.add(i).read()));
        object.add(1).write(now);
    }
    if at.compare_exchange(now, MARK | one as *const Lent as u64, SeqCst, Relaxed).is_err() {
        put_away(one);
    }
    true
}

/// Asks the object at `this` in whichever way it is there now. `ours` says nothing when it isn't ours any more.
///
/// # Safety
/// A living object of that class.
#[inline]
pub unsafe fn ask<C: Class, R>(this: *mut u64, ours: impl Fn(&C::Ours) -> Option<R>, theirs: impl Fn(*mut u64) -> R) -> R {
    loop {
        // SAFETY: as promised; whatever is `Kept` is nothing but the value at that place.
        let answer = match unsafe { enter::<C>(this) } {
            Way::Ours => ours(unsafe { &*std::ptr::from_ref(place(this)).cast::<C::Ours>() }),
            Way::Lent(user) => Some(theirs(user.object())),
            Way::Old => Some(theirs(this)),
        };
        if let Some(answer) = answer {
            return answer;
        }
    }
}

/// Fills the place of a new object.
///
/// # Safety
/// The memory of the object. What `Class::make` reads of it is there already.
pub unsafe fn begin<C: Class>(this: *mut u64, rest: u32) {
    let first = if LENDS.load(Relaxed) {
        let one = spare();
        // SAFETY: nobody else knows it yet.
        unsafe { C::make(one.object.get().cast(), this, rest) };
        MARK | one as *const Lent as u64
    } else {
        C::Ours::with(rest)
    };
    // SAFETY: as promised.
    unsafe { place(this) }.store(first, SeqCst);
}

/// Before an object goes away. True if the game has nothing left to close, and the words of the object mean nothing.
///
/// # Safety
/// An object that nobody uses any more.
pub unsafe fn end<C: Class>(this: *mut u64) -> bool {
    // SAFETY: as promised.
    let now = unsafe { place(this) }.load(SeqCst);
    if let Some(one) = lent(now) {
        // Somebody may still be on the way out of a function that woke the last user. They only count themselves out.
        // SAFETY: as promised.
        unsafe { C::close(one.object.get().cast()) };
        put_away(one);
        return true;
    }
    C::Ours::is_ours(now)
}

#[cfg(test)]
mod tests;
