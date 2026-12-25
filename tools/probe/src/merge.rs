//! A trial with `ELDEN_MERGE=1` and the command `merge 0|1`: holds back state changes of resources until something is drawn, copied or
//! cleared. Changes that are undone before that never reach the driver, the others arrive in one call.
use std::{
    cell::{Cell, UnsafeCell},
    sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed},
};

use elden_common::{hook, log};
use windows::{Win32::Graphics::Direct3D12::*, core::Interface};

#[repr(C)]
#[derive(Clone, Copy)]
struct Barrier {
    kind: u32,
    flags: u32,
    resource: usize,
    subresource: u32,
    before: u32,
    after: u32,
    rest: u32,
}

const ROOM: usize = 96;
const UAV: u32 = 8;

struct Slot {
    list: AtomicUsize,
    count: Cell<usize>,
    /// Made when the first change is held back. Lists live as long as the game.
    held: UnsafeCell<*mut [Barrier; ROOM]>,
}

// SAFETY: a command list is only written by one thread at a time, and its slot belongs to it.
unsafe impl Sync for Slot {}

const EMPTY: Barrier = Barrier { kind: 0, flags: 0, resource: 0, subresource: 0, before: 0, after: 0, rest: 0 };
const SIZE: usize = 1 << 16;
static SLOTS: [Slot; SIZE] =
    [const { Slot { list: AtomicUsize::new(0), count: Cell::new(0), held: UnsafeCell::new(std::ptr::null_mut()) } }; SIZE];
static USED: AtomicUsize = AtomicUsize::new(0);

pub static ON: AtomicU32 = AtomicU32::new(0);
static BARRIER: AtomicUsize = AtomicUsize::new(0);
static ALL_IN: AtomicU64 = AtomicU64::new(0);
static ALL_OUT: AtomicU64 = AtomicU64::new(0);
static CALLS_IN: AtomicU64 = AtomicU64::new(0);
static CALLS_OUT: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static LAST: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

fn slot(list: usize) -> &'static Slot {
    let (last, at) = LAST.get();
    if last == list {
        return &SLOTS[at];
    }
    let mut at = (list >> 4).wrapping_mul(0x9E37_79B9) >> 9 & (SIZE - 1);
    loop {
        let owner = SLOTS[at].list.load(Relaxed);
        if owner == list {
            break;
        }
        if owner == 0 && SLOTS[at].list.compare_exchange(0, list, Relaxed, Relaxed).is_ok() {
            USED.fetch_add(1, Relaxed);
            break;
        }
        if SLOTS[at].list.load(Relaxed) == list {
            break;
        }
        at = at + 1 & (SIZE - 1);
    }
    LAST.set((list, at));
    &SLOTS[at]
}

type Send = unsafe extern "system" fn(usize, u32, *const Barrier);

unsafe fn pass_on(list: usize, count: u32, barriers: *const Barrier) {
    CALLS_OUT.fetch_add(1, Relaxed);
    ALL_OUT.fetch_add(count as u64, Relaxed);
    // SAFETY: the driver's function.
    unsafe { std::mem::transmute::<usize, Send>(BARRIER.load(Relaxed))(list, count, barriers) }
}

static WHY: [AtomicU32; 100] = [const { AtomicU32::new(0) }; 100];

#[inline]
unsafe fn flush(list: usize, why: usize) {
    let s = slot(list);
    if s.count.get() != 0 {
        WHY[why].fetch_add(1, Relaxed);
        // SAFETY: this thread is the one that writes the list.
        unsafe {
            let count = s.count.replace(0);
            pass_on(list, count as u32, (*s.held.get()).cast());
        }
    }
}

unsafe extern "system" fn barrier(list: usize, count: u32, barriers: *const Barrier) {
    CALLS_IN.fetch_add(1, Relaxed);
    ALL_IN.fetch_add(count as u64, Relaxed);
    // SAFETY: the game's own arguments.
    unsafe {
        if ON.load(Relaxed) == 0 {
            flush(list, 99);
            return pass_on(list, count, barriers);
        }
        let s = slot(list);
        if (*s.held.get()).is_null() {
            *s.held.get() = Box::into_raw(Box::new([EMPTY; ROOM]));
        }
        let held = &mut **s.held.get();
        for new in std::slice::from_raw_parts(barriers, count as usize) {
            if new.kind != 0 || new.flags != 0 {
                // Anything but a plain change of state keeps its place in the order.
                if new.kind == 2 && s.count.get() < ROOM {
                    held[s.count.get()] = *new;
                    s.count.set(s.count.get() + 1);
                } else {
                    flush(list, 98);
                    WHY[97].fetch_add(1, Relaxed);
                    pass_on(list, 1, new);
                }
                continue;
            }
            let n = s.count.get();
            let whole = |sub: u32| sub == u32::MAX;
            let same = held[..n].iter().rposition(|h| h.kind == 0 && h.resource == new.resource && h.subresource == new.subresource);
            let clash = held[..n]
                .iter()
                .any(|h| h.kind == 0 && h.resource == new.resource && whole(h.subresource) != whole(new.subresource));
            match same {
                Some(i) if !clash && held[i].after == new.before =>
                {
                    if held[i].before == new.after {
                        if new.after & UAV != 0 {
                            // Two writes after each other still have to wait for each other.
                            held[i] = Barrier { kind: 2, flags: 0, resource: new.resource, subresource: 0, before: 0, after: 0, rest: 0 };
                        } else {
                            held.copy_within(i + 1..n, i);
                            s.count.set(n - 1);
                        }
                    } else {
                        held[i].after = new.after;
                    }
                }
                _ => {
                    if same.is_some() || clash || n == ROOM {
                        flush(list, if clash { 95 } else { 96 });
                    }
                    let n = s.count.get();
                    held[n] = *new;
                    s.count.set(n + 1);
                }
            }
        }
    }
}

/// `without GROUP.STEP...`: passes whose draws and dispatches are left out, to see what they really cost.
static WITHOUT: std::sync::RwLock<Vec<(u32, u32)>> = std::sync::RwLock::new(Vec::new());
static ANY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn without(words: &[&str]) -> Result<String, String> {
    let mut list = Vec::new();
    // `=TEXT`: whatever has this in the name of its shaders.
    let names: Vec<String> = words.iter().filter_map(|w| w.strip_prefix('=')).map(str::to_owned).collect();
    let found = crate::names::without(names);
    for w in words.iter().filter(|w| !w.starts_with('=')) {
        let (from, to) = w.split_once('-').unwrap_or((w, w));
        let number = |s: &str| {
            let (g, p) = s.split_once('.')?;
            Some(u32::from_str_radix(g, 16).ok()? << 8 | u32::from_str_radix(p, 16).ok()?)
        };
        list.push((number(from).ok_or("GROUP.STEP?")?, number(to).ok_or("GROUP.STEP?")?));
    }
    ANY.store(!list.is_empty(), Relaxed);
    *WITHOUT.write().map_err(|_| "lock")? = list;
    Ok(format!("{found} pipelines by name"))
}

fn left_out(index: usize) -> bool {
    if !matches!(index, 12 | 13 | 14 | 59) {
        return false;
    }
    if crate::names::left_out() {
        return true;
    }
    if !ANY.load(Relaxed) {
        return false;
    }
    let pass = crate::capture::pass_number();
    WITHOUT.read().is_ok_and(|l| l.iter().any(|(a, b)| (*a..=*b).contains(&pass)))
}

/// Everything that works on resources first sends what was held back. The arguments pass through as they are: four in registers, the
/// others from the stack.
macro_rules! work {
    ($($name:ident $index:literal ($($a:ident: $t:ty),*);)*) => {
        mod was {
            use super::AtomicUsize;
            $(#[allow(non_upper_case_globals)] pub static $name: AtomicUsize = AtomicUsize::new(0);)*
        }
        $(unsafe extern "system" fn $name(list: usize, $($a: $t),*) -> usize {
            // SAFETY: the game's own arguments.
            unsafe {
                if left_out($index) {
                    return 0;
                }
                flush(list, $index);
                let theirs: unsafe extern "system" fn(usize, $($t),*) -> usize = std::mem::transmute(was::$name.load(Relaxed));
                theirs(list, $($a),*)
            }
        })*
        const WORK: &[(usize, usize, &AtomicUsize)] = &[];
        fn all() -> Vec<(usize, usize, &'static AtomicUsize)> {
            let _ = WORK;
            vec![$(($index, $name as *const () as usize, &was::$name)),*]
        }
    };
}

work! {
    close 9();
    draw 12(a: u32, b: u32, c: u32, d: u32);
    draw_indexed 13(a: u32, b: u32, c: u32, d: i32, e: u32);
    dispatch 14(a: u32, b: u32, c: u32);
    copy_buffer 15(a: usize, b: u64, c: usize, d: u64, e: u64);
    copy_texture 16(a: usize, b: u32, c: u32, d: u32, e: usize, f: usize);
    copy_resource 17(a: usize, b: usize);
    copy_tiles 18(a: usize, b: usize, c: usize, d: usize, e: u64, f: u32);
    resolve 19(a: usize, b: u32, c: usize, d: u32, e: u32);
    bundle 27(a: usize);
    clear_depth 47(a: usize, b: u32, c: f32, d: u8, e: u32, f: usize);
    clear_target 48(a: usize, b: usize, c: u32, d: usize);
    clear_uint 49(a: usize, b: usize, c: usize, d: usize, e: u32, f: usize);
    clear_float 50(a: usize, b: usize, c: usize, d: usize, e: u32, f: usize);
    discard 51(a: usize, b: usize);
    resolve_query 54(a: usize, b: u32, c: u32, d: u32, e: usize, f: u64);
    predication 55(a: usize, b: u64, c: u32);
    indirect 59(a: usize, b: u32, c: usize, d: u64, e: usize, f: u64);
    write_now 66(a: u32, b: usize, c: usize);
    begin_pass 68(a: u32, b: usize, c: usize, d: u32);
    build 72(a: usize, b: u32, c: usize);
    build_info 73(a: usize, b: u32, c: usize);
    copy_scene 74(a: usize, b: usize, c: u32);
    rays 76(a: usize);
    mesh 79(a: u32, b: u32, c: u32);
}

pub fn report() -> String {
    let frames = crate::watch::FRAME.load(Relaxed);
    static THEN: AtomicU32 = AtomicU32::new(0);
    let n = f64::from(frames.wrapping_sub(THEN.swap(frames, Relaxed)).max(1));
    let [a, b, c, d] = [&ALL_IN, &ALL_OUT, &CALLS_IN, &CALLS_OUT].map(|v| v.swap(0, Relaxed) as f64 / n);
    format!("per frame: {a:.0} changes in {c:.0} calls, {b:.0} in {d:.0} passed on; {} lists; why {:?}", USED.load(Relaxed),
        WHY.iter().enumerate().map(|(i, w)| (i, (f64::from(w.swap(0, Relaxed)) / n).round())).filter(|w| w.1 != 0.0).collect::<Vec<_>>())
}

pub fn device(device: &ID3D12Device) {
    if std::env::var_os("ELDEN_MERGE").is_none() || BARRIER.load(Relaxed) != 0 {
        return;
    }
    // SAFETY: plain calls; the indices are those of ID3D12GraphicsCommandList7.
    unsafe {
        let made = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).and_then(|a: ID3D12CommandAllocator| {
            let l: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &a, None)?;
            l.Close()?;
            Ok((a, l))
        });
        let Ok((_allocator, list)) = made else { return log!("merge: no command list") };
        let l = list.as_raw();
        let table = l.cast::<*const usize>().read();
        BARRIER.store(table.add(26).read(), Relaxed);
        for (index, detour, was) in all() {
            was.store(table.add(index).read(), Relaxed);
            hook::method(l, index, detour);
        }
        hook::method(l, 26, barrier as *const () as usize);
        crate::names::follow(device, l);
    }
    log!("state changes can be merged");
}
