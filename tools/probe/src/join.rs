//! A trial with `ELDEN_JOIN=1` and the command `join 0|1`: holds back what is handed to the card until somebody asks for the order of
//! things (a signal, a wait, a new picture), and then hands it over in one go.
use std::{
    ffi::c_void,
    mem::transmute,
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed},
    },
};

use elden_common::{d3d12, hook, log};
use windows::{Win32::Graphics::Direct3D12::*, core::Interface};

pub static ON: AtomicU32 = AtomicU32::new(0);
static QUEUE: AtomicUsize = AtomicUsize::new(0);
static HELD: Mutex<Held> = Mutex::new(Held { lists: Vec::new(), signals: Vec::new() });
static ASKS: AtomicU32 = AtomicU32::new(0);

struct Held {
    lists: Vec<usize>,
    /// Fences and their values, which the card is to reach after the lists.
    signals: Vec<(usize, u64)>,
}
static CALLS: AtomicU32 = AtomicU32::new(0);
static GOES: AtomicU32 = AtomicU32::new(0);
static RESETS: AtomicU32 = AtomicU32::new(0);

static EXECUTE: AtomicUsize = AtomicUsize::new(0);
static SIGNAL: AtomicUsize = AtomicUsize::new(0);
static WAIT: AtomicUsize = AtomicUsize::new(0);
static UPDATE_TILES: AtomicUsize = AtomicUsize::new(0);
static COPY_TILES: AtomicUsize = AtomicUsize::new(0);
static RESET: AtomicUsize = AtomicUsize::new(0);
static COMPLETED: AtomicUsize = AtomicUsize::new(0);
static ON_COMPLETION: AtomicUsize = AtomicUsize::new(0);

fn held() -> MutexGuard<'static, Held> {
    HELD.lock().unwrap_or_else(|e| e.into_inner())
}

type Execute = unsafe extern "system" fn(usize, u32, *const usize);

type Signal = unsafe extern "system" fn(usize, usize, u64) -> i32;

fn give(held: &mut Held) {
    let queue = QUEUE.load(Relaxed);
    if !held.lists.is_empty() {
        GOES.fetch_add(1, Relaxed);
        // SAFETY: the original with lists of the game that it hasn't touched since.
        unsafe { transmute::<usize, Execute>(EXECUTE.load(Relaxed))(queue, held.lists.len() as u32, held.lists.as_ptr()) };
        held.lists.clear();
    }
    let signals = std::mem::take(&mut held.signals);
    for (i, (fence, value)) in signals.iter().enumerate() {
        // Only the last value of each.
        if !signals[i + 1..].iter().any(|(f, _)| f == fence) {
            // SAFETY: the original with a fence of the game, which it keeps until the value is reached.
            unsafe { transmute::<usize, Signal>(SIGNAL.load(Relaxed))(queue, *fence, *value) };
        }
    }
}

/// Somebody wants to know how far the card is with a fence.
fn asked(fence: usize) {
    if ON.load(Relaxed) > 1 {
        let mut held = held();
        if held.signals.iter().any(|(f, _)| *f == fence) {
            ASKS.fetch_add(1, Relaxed);
            give(&mut held);
        }
    }
}

unsafe extern "system" fn completed(fence: usize) -> u64 {
    asked(fence);
    // SAFETY: the original with its own argument.
    unsafe { transmute::<usize, unsafe extern "system" fn(usize) -> u64>(COMPLETED.load(Relaxed))(fence) }
}

unsafe extern "system" fn on_completion(fence: usize, value: u64, event: usize) -> i32 {
    asked(fence);
    // SAFETY: as above.
    unsafe { transmute::<usize, unsafe extern "system" fn(usize, u64, usize) -> i32>(ON_COMPLETION.load(Relaxed))(fence, value, event) }
}

unsafe extern "system" fn signal(queue: usize, fence: usize, value: u64) -> i32 {
    static FOLLOWED: AtomicBool = AtomicBool::new(false);
    if !FOLLOWED.swap(true, Relaxed) {
        // SAFETY: a fence's table of functions.
        let done = unsafe {
            let table = (fence as *const *const usize).read();
            hook::function_into(table.add(8).read(), completed as *const () as usize, &COMPLETED)
                .and_then(|_| hook::function_into(table.add(9).read(), on_completion as *const () as usize, &ON_COMPLETION))
        };
        log!("join: fences {done:?}");
    }
    if queue == QUEUE.load(Relaxed) {
        let mut held = held();
        if ON.load(Relaxed) > 1 && !held.lists.is_empty() {
            held.signals.push((fence, value));
            return 0;
        }
        give(&mut held);
    }
    // SAFETY: the original with its own arguments.
    unsafe { transmute::<usize, Signal>(SIGNAL.load(Relaxed))(queue, fence, value) }
}

pub fn flush() {
    if QUEUE.load(Relaxed) != 0 {
        give(&mut held());
    }
}

unsafe extern "system" fn execute(queue: usize, count: u32, lists: *const usize) {
    if queue != QUEUE.load(Relaxed) {
        // SAFETY: the original with its own arguments.
        return unsafe { transmute::<usize, Execute>(EXECUTE.load(Relaxed))(queue, count, lists) };
    }
    CALLS.fetch_add(1, Relaxed);
    // SAFETY: the arguments of the call.
    let lists = unsafe { std::slice::from_raw_parts(lists, count as usize) };
    static FOLLOWED: AtomicBool = AtomicBool::new(false);
    if let Some(first) = lists.first()
        && !FOLLOWED.swap(true, Relaxed)
    {
        // SAFETY: a command list's table of functions.
        let done = unsafe {
            let real = ((*first as *const *const usize).read()).add(10).read();
            hook::function_into(real, reset as *const () as usize, &RESET)
        };
        log!("join: lists {done:?}");
    }
    let mut held = held();
    held.lists.extend(lists);
    if ON.load(Relaxed) == 0 || held.lists.len() > 400 {
        give(&mut held);
    }
}

unsafe extern "system" fn reset(list: usize, allocator: usize, pipeline: usize) -> i32 {
    if ON.load(Relaxed) != 0 {
        let mut held = held();
        if held.lists.contains(&list) {
            RESETS.fetch_add(1, Relaxed);
            give(&mut held);
        }
    }
    // SAFETY: the original with its own arguments.
    unsafe { transmute::<usize, unsafe extern "system" fn(usize, usize, usize) -> i32>(RESET.load(Relaxed))(list, allocator, pipeline) }
}

macro_rules! after_all {
    ($($name:ident $original:ident ($($a:ident: $t:ty),*);)*) => {
        $(unsafe extern "system" fn $name(queue: usize, $($a: $t),*) -> i32 {
            if queue == QUEUE.load(Relaxed) {
                flush();
            }
            // SAFETY: the original with its own arguments.
            unsafe { transmute::<usize, unsafe extern "system" fn(usize, $($t),*) -> i32>($original.load(Relaxed))(queue, $($a),*) }
        })*
    };
}

after_all! {
    wait WAIT(fence: usize, value: u64);
    update_tiles UPDATE_TILES(a: usize, b: usize, c: usize, d: usize, e: usize, f: usize, g: usize, h: usize, i: usize, j: usize);
    copy_tiles COPY_TILES(a: usize, b: usize, c: usize, d: usize, e: usize, f: usize);
}

pub fn follow(queue: &ID3D12CommandQueue) {
    // SAFETY: a plain call.
    if std::env::var_os("ELDEN_JOIN").is_none() || unsafe { queue.GetDesc() }.Type != D3D12_COMMAND_LIST_TYPE_DIRECT {
        return;
    }
    if QUEUE.compare_exchange(0, queue.as_raw() as usize, Relaxed, Relaxed).is_err() {
        return;
    }
    // SAFETY: a queue's table of functions, and functions with the same arguments.
    let done = unsafe {
        let table = (queue.as_raw() as *const c_void).cast::<*const usize>().read();
        let real = |index: usize| table.add(index).read();
        hook::function_into(d3d12::real_execute().unwrap_or(real(10)), execute as *const () as usize, &EXECUTE)
            .and_then(|_| hook::function_into(real(14), signal as *const () as usize, &SIGNAL))
            .and_then(|_| hook::function_into(real(15), wait as *const () as usize, &WAIT))
            .and_then(|_| hook::function_into(real(8), update_tiles as *const () as usize, &UPDATE_TILES))
            .and_then(|_| hook::function_into(real(9), copy_tiles as *const () as usize, &COPY_TILES))
    };
    log!("join: {done:?}");
}

pub fn report() -> String {
    let frames = crate::watch::FRAME.load(Relaxed);
    static THEN: AtomicU32 = AtomicU32::new(0);
    let n = f64::from(frames.wrapping_sub(THEN.swap(frames, Relaxed)).max(1));
    let [calls, goes, resets, asks] = [&CALLS, &GOES, &RESETS, &ASKS].map(|v| f64::from(v.swap(0, Relaxed)) / n);
    format!("per frame: {calls:.1} calls, {goes:.1} passed on, {resets:.2} for resets, {asks:.2} asked")
}
