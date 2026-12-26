//! Follows what the game has set on each command list, so that own work can go into the middle of one: afterwards
//! everything is put back, and the game goes on without noticing.
use std::{
    cell::UnsafeCell,
    ffi::c_void,
    mem::transmute,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering::*},
};

use elden_common::{hook, log};
use windows::{
    Win32::Graphics::Direct3D12::*,
    core::{IUnknown, Interface},
};

use crate::{
    characters, motion,
    passes::{self, Other, Pass},
    rays::{self, together},
    shaders, textures,
};

pub const GRAPHICS: usize = 0;
pub const COMPUTE: usize = 1;
/// Root signatures can't have more parameters.
const PARAMETERS: usize = 64;

/// The root signature and what is bound to it.
#[derive(Clone, Copy)]
pub struct Side {
    pub root: usize,
    /// Which parameters are set, and which of those are addresses of constants instead of tables.
    set: u64,
    constants: u64,
    values: [u64; PARAMETERS],
}

#[derive(Clone, Copy)]
pub struct State {
    pub heaps: [usize; 2],
    heap_count: u32,
    /// What the game has set, and what is set in its place.
    pub pipeline: usize,
    actual: usize,
    other: Other,
    pub pass: Pass,
    /// There is a target for motion behind those of the game.
    extended: bool,
    /// The buffer with old bones is bound.
    buffer: bool,
    /// The pipeline for rays, if one was set after the last other one.
    pub object: usize,
    /// What the game gave to set its targets: how many, one after the other, where, depth.
    targets: (u32, i32, [usize; 8], usize),
    pub sides: [Side; 2],
}

const NOTHING: State = State {
    heaps: [0; 2],
    heap_count: 0,
    pipeline: 0,
    actual: 0,
    other: Other::NONE,
    pass: Pass::Other,
    extended: false,
    buffer: false,
    object: 0,
    targets: (0, 0, [0; 8], 0),
    sides: [NO_SIDE; 2],
};

struct Slot {
    list: AtomicUsize,
    state: UnsafeCell<State>,
}

// SAFETY: a command list is only ever used by one thread at a time, and each has a slot of its own.
unsafe impl Sync for Slot {}

const SLOTS: usize = 2048;
const NO_SIDE: Side = Side { root: 0, set: 0, constants: 0, values: [0; PARAMETERS] };
static TABLE: [Slot; SLOTS] = [const {
    Slot {
        list: AtomicUsize::new(0),
        state: UnsafeCell::new(NOTHING),
    }
}; SLOTS];
static SPARE: Slot = Slot { list: AtomicUsize::new(1), state: UnsafeCell::new(NOTHING) };

/// The state of a list. Lists keep their slot for good: the game has about a hundred and uses them again and again.
#[inline]
pub fn state(list: usize) -> *mut State {
    let mut i = (list >> 5).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 53;
    for _ in 0..SLOTS {
        let slot = &TABLE[i];
        let key = slot.list.load(Relaxed);
        if key == list {
            return slot.state.get();
        }
        if key == 0 && slot.list.compare_exchange(0, list, Relaxed, Relaxed).is_ok() {
            return slot.state.get();
        }
        if slot.list.load(Relaxed) == list {
            return slot.state.get();
        }
        i = (i + 1) % SLOTS;
    }
    SPARE.state.get()
}

const COUNT: usize = 16;
static ORIGINALS: [AtomicUsize; COUNT] = [const { AtomicUsize::new(0) }; COUNT];

macro_rules! original {
    ($slot:expr, ($($type:ty),*) -> $result:ty, ($($arg:expr),*)) => {{
        // SAFETY: filled with the function of this signature before the detour went in.
        let f: unsafe extern "system" fn($($type),*) -> $result = unsafe { transmute(ORIGINALS[$slot].load(Relaxed)) };
        unsafe { f($($arg),*) }
    }};
}

/// Starts following. All lists share one table of functions, so any list will do.
pub fn follow(device: &ID3D12Device) {
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.swap(true, Relaxed) {
        return;
    }
    // SAFETY: plain calls; the indices are those of ID3D12GraphicsCommandList.
    unsafe {
        let made = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).and_then(|a: ID3D12CommandAllocator| {
            let l: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &a, None)?;
            // While it is open: nothing says that a closed one has the same.
            let functions = l.as_raw().cast::<usize>().read();
            l.Close()?;
            Ok((a, l, functions))
        });
        let (_allocator, list, functions) = match made {
            Ok(made) => made,
            Err(e) => return log!("no command list to follow: {e}"),
        };
        let methods: [(usize, usize); COUNT] = [
            (10, reset as *const () as usize),
            (12, draw as *const () as usize),
            (25, set_pipeline as *const () as usize),
            (28, set_heaps as *const () as usize),
            (29, compute_root as *const () as usize),
            (30, graphics_root as *const () as usize),
            (31, compute_table as *const () as usize),
            (32, graphics_table as *const () as usize),
            (37, compute_constants as *const () as usize),
            (38, graphics_constants as *const () as usize),
            (46, set_targets as *const () as usize),
            (13, draw_indexed as *const () as usize),
            (75, set_object as *const () as usize),
            (76, dispatch_rays as *const () as usize),
            (26, barrier as *const () as usize),
            (72, build as *const () as usize),
        ];
        if list.as_raw().cast::<usize>().read() != functions {
            log!("closed lists have other functions than open ones");
        }
        let rays = list.cast::<ID3D12GraphicsCommandList4>().is_ok();
        for (slot, (index, detour)) in methods.into_iter().enumerate().filter(|(_, (i, _))| *i < 60 || rays) {
            ORIGINALS[slot].store((functions as *const usize).add(index).read(), Relaxed);
            hook::table_entry(functions, index, detour);
        }
    }
}

unsafe extern "system" fn reset(list: usize, allocator: usize, pipeline: usize) -> i32 {
    // SAFETY: the thread that resets a list is the one that uses it.
    let state = unsafe { &mut *state(list) };
    state.heap_count = 0;
    state.pipeline = pipeline;
    state.actual = pipeline;
    state.other = passes::of(pipeline).1;
    state.pass = Pass::Other;
    state.extended = false;
    state.buffer = false;
    state.object = 0;
    state.targets.0 = 0;
    for side in &mut state.sides {
        side.root = 0;
        side.set = 0;
    }
    original!(0, (usize, usize, usize) -> i32, (list, allocator, pipeline))
}

unsafe extern "system" fn draw(list: usize, vertices: u32, instances: u32, first: u32, first_instance: u32) {
    // SAFETY: as above.
    if (vertices == 3 || vertices == 4) && unsafe { (*state(list)).pass } != Pass::Other && passes::replaced(list) {
        return;
    }
    original!(1, (usize, u32, u32, u32, u32) -> (), (list, vertices, instances, first, first_instance))
}

unsafe extern "system" fn set_pipeline(list: usize, pipeline: usize) {
    let (pass, other) = passes::of(pipeline);
    // SAFETY: as above.
    let actual = unsafe {
        let state = &mut *state(list);
        state.pipeline = pipeline;
        state.object = 0;
        state.pass = pass;
        state.other = other;
        state.actual = state.fitting();
        state.actual
    };
    textures::watch(pass != Pass::Other);
    original!(2, (usize, usize) -> (), (list, actual))
}

#[cfg(feature = "rig")]
pub static DRY: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

impl State {
    /// The form of the game's pipeline that fits what is drawn next.
    #[inline]
    fn fitting(&self) -> usize {
        if self.other.is_water() {
            return self.other.of_water().filter(|_| rays::for_water()).unwrap_or(self.pipeline);
        }
        let other = if self.extended { self.other.pick(|| self.buffer && characters::moving()) } else { None };
        #[cfg(feature = "rig")]
        if self.extended && crate::settings::test(7, 0.0) == 2.0 {
            let slot = usize::from(self.buffer) + 2 * usize::from(characters::moving());
            DRY[slot].fetch_add(1, Relaxed);
            return self.pipeline;
        }
        other.unwrap_or(self.pipeline)
    }

    #[inline]
    fn correct(&mut self, list: usize) {
        let fitting = self.fitting();
        if fitting != self.actual && fitting != 0 {
            self.actual = fitting;
            original!(2, (usize, usize) -> (), (list, fitting));
        }
    }
}

unsafe extern "system" fn draw_indexed(list: usize, indices: u32, instances: u32, first: u32, base: i32, first_instance: u32) {
    // SAFETY: as above.
    let state = unsafe { &mut *state(list) };
    if state.extended && state.other != Other::NONE {
        if state.other == Other::POSSIBLE && characters::moving() {
            state.other = Other::NONE;
            shaders::request(state.pipeline);
        }
        // The game sets a pipeline once for several things, and only some of them may move.
        state.correct(list);
    }
    original!(11, (usize, u32, u32, u32, i32, u32) -> (), (list, indices, instances, first, base, first_instance))
}

unsafe extern "system" fn set_object(list: usize, object: usize) {
    // SAFETY: as above.
    unsafe {
        let state = &mut *state(list);
        state.object = object;
        state.pass = Pass::Other;
    }
    original!(12, (usize, usize) -> (), (list, object))
}

unsafe extern "system" fn dispatch_rays(list: usize, desc: *const D3D12_DISPATCH_RAYS_DESC) {
    // SAFETY: the game's description.
    let replaced = || rays::replaced(list, unsafe { &*desc });
    if !std::panic::catch_unwind(std::panic::AssertUnwindSafe(replaced)).unwrap_or(false) {
        original!(13, (usize, *const D3D12_DISPATCH_RAYS_DESC) -> (), (list, desc))
    }
}

unsafe extern "system" fn barrier(list: usize, count: u32, barriers: *const D3D12_RESOURCE_BARRIER) {
    if together::on() && count > 0 {
        // SAFETY: the game's array.
        return together::barriers(list, unsafe { std::slice::from_raw_parts(barriers, count as usize) });
    }
    original!(14, (usize, u32, *const D3D12_RESOURCE_BARRIER) -> (), (list, count, barriers));
}

type Build = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC;

unsafe extern "system" fn build(list: usize, what: *const Build, count: u32, more: usize) {
    // SAFETY: the game's description.
    if together::on() && together::put_off(list, unsafe { &*what }, count) {
        return;
    }
    original!(15, (usize, *const Build, u32, usize) -> (), (list, what, count, more));
}

/// The game's list doesn't get to see these two again.
pub fn barrier_now(list: usize, barriers: &[D3D12_RESOURCE_BARRIER]) {
    original!(14, (usize, u32, *const D3D12_RESOURCE_BARRIER) -> (), (list, barriers.len() as u32, barriers.as_ptr()));
}

pub fn build_now(list: usize, what: &Build) {
    original!(15, (usize, *const Build, u32, usize) -> (), (list, what, 0, 0));
}

/// The first of the game's targets.
pub fn target(list: usize) -> Option<usize> {
    // SAFETY: as above.
    let (count, _, targets, _) = unsafe { (*state(list)).targets };
    (count > 0).then_some(targets[0])
}

/// Sets the game's targets once more, after own ones.
pub fn targets_again(list: usize) {
    // SAFETY: as above.
    let (count, single, targets, depth) = unsafe { (*state(list)).targets };
    let depth = if depth == 0 { std::ptr::null() } else { &raw const depth };
    original!(10, (usize, u32, *const usize, i32, *const usize) -> (), (list, count, targets.as_ptr(), single, depth))
}

unsafe extern "system" fn set_targets(list: usize, count: u32, targets: *const usize, single: i32, depth: *const usize) {
    // SAFETY: as above, and the game's array.
    let (six, state) = unsafe {
        let one = |i: usize| if single != 0 { targets.read() + i * textures::target_step() } else { targets.add(i).read() };
        let six = if count == 5 { motion::extended(std::array::from_fn(one)) } else { None };
        let state = &mut *state(list);
        let given = if single != 0 { count.min(1) } else { count.min(8) } as usize;
        let all = std::array::from_fn(|i| if i < given { targets.add(i).read() } else { 0 });
        state.targets = (count, single, all, if depth.is_null() { 0 } else { depth.read() });
        (six, state)
    };
    match &six {
        Some(six) => original!(10, (usize, u32, *const usize, i32, *const usize) -> (), (list, 6, six.as_ptr(), 0, depth)),
        None => original!(10, (usize, u32, *const usize, i32, *const usize) -> (), (list, count, targets, single, depth)),
    }
    if state.extended != six.is_some() {
        state.extended = six.is_some();
        // The pipeline can stay from one set of targets to the next.
        state.correct(list);
    }
    characters::set_surfaces(six.is_some());
}

unsafe extern "system" fn set_heaps(list: usize, count: u32, heaps: *const usize) {
    // SAFETY: as above, and the game's array.
    unsafe {
        let state = &mut *state(list);
        state.heap_count = count.min(2);
        for i in 0..state.heap_count as usize {
            state.heaps[i] = heaps.add(i).read();
        }
    }
    original!(3, (usize, u32, *const usize) -> (), (list, count, heaps))
}

fn root(list: usize, side: usize, root: usize) {
    // SAFETY: as above.
    let side = unsafe { &mut (*state(list)).sides[side] };
    // Setting the same one again keeps what is bound to it.
    if side.root != root {
        side.root = root;
        side.set = 0;
    }
}

#[inline]
fn bind(list: usize, side: usize, parameter: u32, value: u64, constants: bool) {
    // SAFETY: as above.
    let side = unsafe { &mut (*state(list)).sides[side] };
    let bit = 1u64 << (parameter % 64);
    side.set |= bit;
    side.constants = if constants { side.constants | bit } else { side.constants & !bit };
    side.values[parameter as usize % PARAMETERS] = value;
}

unsafe extern "system" fn compute_root(list: usize, signature: usize) {
    root(list, COMPUTE, signature);
    original!(4, (usize, usize) -> (), (list, signature))
}

unsafe extern "system" fn graphics_root(list: usize, signature: usize) {
    root(list, GRAPHICS, signature);
    original!(5, (usize, usize) -> (), (list, signature));
    give_buffer(list, signature);
}

/// The changed shaders read old bones from a buffer that the game knows nothing about.
fn give_buffer(list: usize, signature: usize) {
    let address = characters::address();
    let parameter = textures::buffer_at(signature).filter(|_| address != 0);
    let raw = list as *mut c_void;
    // SAFETY: the list the game is recording on this thread, and its state; the buffer stays for good.
    unsafe {
        (*state(list)).buffer = parameter.is_some();
        if let Some((parameter, commands)) = parameter.zip(ID3D12GraphicsCommandList::from_raw_borrowed(&raw)) {
            commands.SetGraphicsRootShaderResourceView(parameter, address);
        }
    }
}

macro_rules! bindings {
    ($($name:ident $slot:literal $side:ident $constants:literal),*) => { $(
        unsafe extern "system" fn $name(list: usize, parameter: u32, value: u64) {
            bind(list, $side, parameter, value, $constants);
            original!($slot, (usize, u32, u64) -> (), (list, parameter, value))
        }
    )* };
}
bindings!(
    compute_table 6 COMPUTE false, graphics_table 7 GRAPHICS false,
    compute_constants 8 COMPUTE true, graphics_constants 9 GRAPHICS true
);

impl Side {
    pub fn value(&self, parameter: u32) -> Option<u64> {
        (self.set >> (parameter % 64) & 1 == 1).then(|| self.values[parameter as usize % PARAMETERS])
    }
}

/// Does own work on the game's list, then puts back everything that the game believes to be set. Render targets, view and
/// topology have to be left alone by `work`.
pub fn aside<R>(list: usize, work: impl FnOnce(&ID3D12GraphicsCommandList) -> R) -> Option<R> {
    let raw = list as *mut c_void;
    // SAFETY: the list the game is recording on this thread, and its state.
    let (commands, before) = unsafe { (ID3D12GraphicsCommandList::from_raw_borrowed(&raw)?, *state(list)) };
    let result = work(commands);
    if before.heap_count > 0 {
        original!(3, (usize, u32, *const usize) -> (), (list, before.heap_count, before.heaps.as_ptr()));
    }
    for (i, side) in before.sides.iter().enumerate().filter(|(_, s)| s.root != 0) {
        original!(if i == COMPUTE { 4 } else { 5 }, (usize, usize) -> (), (list, side.root));
        if i == GRAPHICS {
            give_buffer(list, side.root);
        }
        let mut left = side.set;
        while left != 0 {
            let parameter = left.trailing_zeros();
            left &= left - 1;
            let constants = side.constants >> parameter & 1 == 1;
            let slot = 6 + usize::from(i == GRAPHICS) + 2 * usize::from(constants);
            original!(slot, (usize, u32, u64) -> (), (list, parameter, side.values[parameter as usize]));
        }
    }
    if before.object != 0 {
        original!(12, (usize, usize) -> (), (list, before.object));
    } else if before.actual != 0 {
        original!(2, (usize, usize) -> (), (list, before.actual));
    }
    // SAFETY: as above.
    unsafe { *state(list) = before };
    Some(result)
}

/// The game's heap of a kind that is set on a list.
pub fn heap(list: usize, kind: D3D12_DESCRIPTOR_HEAP_TYPE) -> Option<ID3D12DescriptorHeap> {
    // SAFETY: heaps that are set on a list being recorded are alive.
    unsafe {
        let state = &*state(list);
        state.heaps[..state.heap_count as usize].iter().find_map(|h| {
            let raw = *h as *mut c_void;
            let heap = IUnknown::from_raw_borrowed(&raw)?.cast::<ID3D12DescriptorHeap>().ok()?;
            (heap.GetDesc().Type == kind).then_some(heap)
        })
    }
}
