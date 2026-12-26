//! Finds the command at which the graphics card hangs. With `ELDEN_CRUMBS=SECONDS` every list leaves two numbers in memory: the
//! command that the card has come to, and the last one it is done with. If they stand still for that long while a list is under
//! way, everything about the place is written down, long before the driver gives up on the card.
use std::{
    cell::Cell,
    collections::{BTreeMap, HashMap, VecDeque},
    fmt::Write as _,
    io::Write as _,
    mem::transmute,
    sync::{
        LazyLock, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*},
    },
    time::{Duration, Instant},
};

use elden_common::{hook, log, shader};
use windows::{
    Win32::{
        Graphics::{Direct3D12::*, Dxgi::Common::DXGI_SAMPLE_DESC},
        System::Diagnostics::Debug::RtlCaptureStackBackTrace,
    },
    core::Interface,
};

type P = usize;

/// Lists that can be under way at once.
const PLACES: usize = 1 << 16;
const STEP: usize = 16;
/// Lists that are described when the card hangs.
const SHOWN: usize = 12;

static ORIGINALS: [AtomicUsize; 81] = [const { AtomicUsize::new(0) }; 81];
static CREATE: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
/// The numbers, as the card and as the processor see them.
static BUFFER: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static NEXT: AtomicU32 = AtomicU32::new(0);
/// Which list each place belongs to, by its number.
static OWNERS: [AtomicU32; PLACES] = [const { AtomicU32::new(0) }; PLACES];
static FRAME: AtomicU32 = AtomicU32::new(0);
static REPORTS: AtomicU32 = AtomicU32::new(0);
static MARKS: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, PartialEq, Debug)]
enum What {
    Draw,
    DrawIndexed,
    Dispatch,
    CopyBuffer,
    CopyTexture,
    CopyResource,
    Resolve,
    Barrier,
    ClearDepth,
    ClearTarget,
    ClearUint,
    ClearFloat,
    ResolveQuery,
    Indirect,
    Build,
    Rays,
    Barriers,
    /// From here on nothing that the card works on by itself.
    Topology,
    View,
    Scissor,
    Pipeline,
    Heaps,
    Root,
    Argument,
    Constants,
    Indices,
    Vertices,
    Targets,
    QueryBegin,
    QueryEnd,
    Predicate,
    StateObject,
    End,
}

impl What {
    fn is_work(self) -> bool {
        (self as u32) < What::Topology as u32
    }
}

#[derive(Clone, Copy)]
struct Event {
    what: What,
    /// 1 for compute.
    side: u8,
    number: u32,
    a: [u64; 3],
}

#[derive(Default)]
struct Recording {
    list: P,
    /// Direct and compute lists only: the others can't leave numbers everywhere.
    follows: bool,
    open: bool,
    place: u32,
    number: u32,
    /// The last number that the card will leave there.
    last: u32,
    events: Vec<Event>,
}

struct Flight {
    queue: P,
    list: P,
    place: u32,
    number: u32,
    last: u32,
    events: Vec<Event>,
    since: Instant,
    frame: u32,
    seen: bool,
}

static PASSED: AtomicU32 = AtomicU32::new(0);
/// Places of lists that are submitted again and again without being recorded anew.
static KEPT: [AtomicBool; PLACES] = [const { AtomicBool::new(false) }; PLACES];

/// Each list object keeps its recording for good.
static LISTS: LazyLock<Mutex<HashMap<P, usize>>> = LazyLock::new(Default::default);
static FLIGHTS: Mutex<VecDeque<Flight>> = Mutex::new(VecDeque::new());
static DONE: Mutex<VecDeque<Flight>> = Mutex::new(VecDeque::new());
static SPARE: Mutex<Vec<Vec<Event>>> = Mutex::new(Vec::new());
static NAMES: LazyLock<Mutex<HashMap<P, String>>> = LazyLock::new(Default::default);

thread_local! {
    static LAST: Cell<(P, *mut Recording)> = const { Cell::new((0, std::ptr::null_mut())) };
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// How long the card may stand still, in seconds.
fn limit() -> Option<f32> {
    static LIMIT: OnceLock<Option<f32>> = OnceLock::new();
    *LIMIT.get_or_init(|| std::env::var("ELDEN_CRUMBS").ok()?.parse().ok())
}

macro_rules! original {
    ($slot:expr, ($($type:ty),*) -> $result:ty, ($($arg:expr),*)) => {{
        // SAFETY: filled with the function of this signature before the detour went in.
        let f: unsafe extern "system" fn($($type),*) -> $result = unsafe { transmute(ORIGINALS[$slot].load(Relaxed)) };
        unsafe { f($($arg),*) }
    }};
}

fn numbers(place: u32) -> *mut [u32; 4] {
    (BUFFER[1].load(Relaxed) as usize + place as usize * STEP) as *mut [u32; 4]
}

/// The command that the card has come to, and the last one it is done with.
fn read(place: u32) -> [u32; 2] {
    // SAFETY: the buffer stays mapped, and the place is inside of it.
    let [come, _, done, _] = unsafe { numbers(place).read_volatile() };
    [come, done]
}

impl Recording {
    fn begin(&mut self) {
        loop {
            self.number = NEXT.fetch_add(1, Relaxed);
            self.place = self.number % PLACES as u32;
            if !KEPT[self.place as usize].load(Relaxed) {
                break;
            }
        }
        OWNERS[self.place as usize].store(self.number, Relaxed);
        // SAFETY: as in `read`; whatever used this place is over for thousands of lists.
        unsafe { numbers(self.place).write_volatile([0; 4]) };
        self.events = lock(&SPARE).pop().unwrap_or_else(|| Vec::with_capacity(2048));
        self.events.clear();
        self.last = 0;
        self.open = true;
    }

    fn put_away(&mut self, queue: P, seen: bool) {
        // Many are begun and thrown away without anything in them.
        let finished = self.events.iter().rev().take(40).any(|e| e.what == What::End);
        if !seen && !(finished && self.events.iter().any(|e| e.what.is_work())) {
            self.events.clear();
        }
        if !self.events.is_empty() {
            lock(&FLIGHTS).push_back(Flight {
                queue,
                list: self.list,
                place: self.place,
                number: self.number,
                last: self.last,
                events: std::mem::take(&mut self.events),
                since: Instant::now(),
                frame: FRAME.load(Relaxed),
                seen,
            });
        }
    }
}

/// A list is recorded by one thread at a time, so its recording has one user as well.
fn recording(list: P) -> Option<&'static mut Recording> {
    let (known, mut kept) = LAST.get();
    if known != list {
        kept = *lock(&LISTS).entry(list).or_insert_with(|| {
            let raw = list as *mut std::ffi::c_void;
            // SAFETY: a live list.
            let kind = unsafe { ID3D12GraphicsCommandList::from_raw_borrowed(&raw).map(|l| l.GetType()) };
            let follows = matches!(kind, Some(D3D12_COMMAND_LIST_TYPE_DIRECT | D3D12_COMMAND_LIST_TYPE_COMPUTE));
            Box::into_raw(Box::new(Recording { list, follows, ..Default::default() })) as usize
        }) as *mut Recording;
        LAST.set((list, kept));
    }
    // SAFETY: never freed.
    let r = unsafe { &mut *kept };
    if r.follows && !r.open {
        r.begin();
    }
    r.follows.then_some(r)
}

fn note(list: P, what: What, side: u8, number: u32, a: [u64; 3]) {
    if let Some(r) = recording(list) {
        r.events.push(Event { what, side, number, a });
    }
}

fn mark(list: P, place: u32, done: bool, value: u32) {
    let parameter = D3D12_WRITEBUFFERIMMEDIATE_PARAMETER {
        Dest: BUFFER[0].load(Relaxed) + (place as usize * STEP) as u64 + if done { 8 } else { 0 },
        Value: value,
    };
    let mode = if done { D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_OUT } else { D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_IN };
    // SAFETY: a live list of a kind that has this function, and a place inside of the buffer.
    unsafe {
        let table = (list as *const *const usize).read();
        let write: unsafe extern "system" fn(P, u32, *const D3D12_WRITEBUFFERIMMEDIATE_PARAMETER, *const D3D12_WRITEBUFFERIMMEDIATE_MODE) = transmute(table.add(66).read());
        write(list, 1, &parameter, &mode);
    }
    MARKS.fetch_add(1, Relaxed);
}

/// Work for the card, between its two numbers.
fn work(list: P, what: What, side: u8, number: u32, a: [u64; 3], call: impl FnOnce()) {
    let Some(r) = recording(list) else { return call() };
    r.events.push(Event { what, side, number, a });
    let (place, n) = (r.place, r.events.len() as u32);
    r.last = n;
    mark(list, place, false, n);
    call();
    mark(list, place, true, n);
}

fn pair(a: u32, b: u32) -> u64 {
    u64::from(a) << 32 | u64::from(b)
}

unsafe extern "system" fn close(list: P) -> i32 {
    // Our own mods add commands when a list is closed, so it stays open until that is done.
    let r = recording(list).map(|r| {
        r.events.push(Event { what: What::End, side: 0, number: 0, a: [0; 3] });
        r.last = r.events.len() as u32;
        mark(list, r.place, true, r.last);
        r
    });
    let result = original!(9, (P) -> i32, (list));
    if let Some(r) = r {
        r.open = false;
    }
    result
}

unsafe extern "system" fn reset(list: P, memory: P, pipeline: P) -> i32 {
    let result = original!(10, (P, P, P) -> i32, (list, memory, pipeline));
    if result >= 0 {
        // What nobody has seen being submitted may be under way all the same.
        if let Some(&old) = lock(&LISTS).get(&list) {
            // SAFETY: never freed, and nobody else records this list now.
            let old = unsafe { &mut *(old as *mut Recording) };
            old.put_away(0, false);
            old.open = false;
        }
        note(list, What::Pipeline, 0, 0, [pipeline as u64, 0, 0]);
    }
    result
}

unsafe extern "system" fn draw(list: P, vertices: u32, instances: u32, first: u32, from: u32) {
    work(list, What::Draw, 0, 0, [pair(vertices, instances), pair(first, from), 0], || original!(12, (P, u32, u32, u32, u32) -> (), (list, vertices, instances, first, from)));
}

/// Who draws things with this many corners, for `x "whodraws CORNERS"`, and how many more times to tell.
pub static WANTED: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

unsafe extern "system" fn draw_indexed(list: P, indices: u32, instances: u32, first: u32, base: i32, from: u32) {
    if WANTED[0].load(Relaxed) == indices && instances > 60 && WANTED[1].load(Relaxed) > 0 {
        WANTED[1].fetch_sub(1, Relaxed);
        log!("whodraws: {indices} x {instances} in frame {}: {}", FRAME.load(Relaxed), crate::early::callers());
    }
    work(list, What::DrawIndexed, 0, 0, [pair(indices, instances), pair(first, base as u32), u64::from(from)], || {
        original!(13, (P, u32, u32, u32, i32, u32) -> (), (list, indices, instances, first, base, from))
    });
}

unsafe extern "system" fn dispatch(list: P, x: u32, y: u32, z: u32) {
    work(list, What::Dispatch, 1, 0, [u64::from(x), u64::from(y), u64::from(z)], || original!(14, (P, u32, u32, u32) -> (), (list, x, y, z)));
}

unsafe extern "system" fn copy_buffer(list: P, to: P, a: u64, from: P, b: u64, size: u64) {
    work(list, What::CopyBuffer, 0, 0, [to as u64, from as u64, size], || original!(15, (P, P, u64, P, u64, u64) -> (), (list, to, a, from, b, size)));
}

unsafe extern "system" fn copy_texture(list: P, to: *const usize, x: u32, y: u32, z: u32, from: *const usize, part: P) {
    // SAFETY: both descriptions begin with the resource.
    let things = unsafe { [to.read() as u64, from.read() as u64, pair(x, y)] };
    work(list, What::CopyTexture, 0, 0, things, || original!(16, (P, *const usize, u32, u32, u32, *const usize, P) -> (), (list, to, x, y, z, from, part)));
}

unsafe extern "system" fn copy_resource(list: P, to: P, from: P) {
    work(list, What::CopyResource, 0, 0, [to as u64, from as u64, 0], || original!(17, (P, P, P) -> (), (list, to, from)));
}

unsafe extern "system" fn resolve(list: P, to: P, a: u32, from: P, b: u32, format: i32) {
    work(list, What::Resolve, 0, format as u32, [to as u64, from as u64, 0], || original!(19, (P, P, u32, P, u32, i32) -> (), (list, to, a, from, b, format)));
}

unsafe extern "system" fn topology(list: P, kind: i32) {
    note(list, What::Topology, 0, kind as u32, [0; 3]);
    original!(20, (P, i32) -> (), (list, kind));
}

unsafe extern "system" fn view(list: P, count: u32, views: *const D3D12_VIEWPORT) {
    if count > 0 {
        // SAFETY: the caller's array.
        let v = unsafe { *views };
        note(list, What::View, 0, count, [pair(v.Width.to_bits(), v.Height.to_bits()), pair(v.TopLeftX.to_bits(), v.TopLeftY.to_bits()), pair(v.MinDepth.to_bits(), v.MaxDepth.to_bits())]);
    }
    original!(21, (P, u32, *const D3D12_VIEWPORT) -> (), (list, count, views));
}

unsafe extern "system" fn scissor(list: P, count: u32, areas: *const [i32; 4]) {
    if count > 0 {
        // SAFETY: the caller's array.
        let r = unsafe { *areas };
        note(list, What::Scissor, 0, count, [pair(r[0] as u32, r[1] as u32), pair(r[2] as u32, r[3] as u32), 0]);
    }
    original!(22, (P, u32, *const [i32; 4]) -> (), (list, count, areas));
}

unsafe extern "system" fn pipeline(list: P, state: P) {
    note(list, What::Pipeline, 0, 0, [state as u64, 0, 0]);
    original!(25, (P, P) -> (), (list, state));
}

unsafe extern "system" fn barrier(list: P, count: u32, barriers: *const D3D12_RESOURCE_BARRIER) {
    let mut first = [0; 3];
    if count > 0 {
        // SAFETY: the caller's array; the kind says what the first one is.
        unsafe {
            let b = &*barriers;
            if b.Type == D3D12_RESOURCE_BARRIER_TYPE_TRANSITION {
                let t = &b.Anonymous.Transition;
                first = [t.pResource.as_ref().map_or(0, |r| r.as_raw() as u64), pair(t.StateBefore.0 as u32, t.StateAfter.0 as u32), b.Flags.0 as u64];
            }
        }
    }
    work(list, What::Barrier, 0, count, first, || original!(26, (P, u32, *const D3D12_RESOURCE_BARRIER) -> (), (list, count, barriers)));
}

unsafe extern "system" fn heaps(list: P, count: u32, all: *const u64) {
    // SAFETY: the caller's array.
    let get = |i: u32| if i < count { unsafe { all.add(i as usize).read() } } else { 0 };
    note(list, What::Heaps, 0, count, [get(0), get(1), 0]);
    original!(28, (P, u32, *const u64) -> (), (list, count, all));
}

unsafe extern "system" fn root<const INDEX: usize>(list: P, signature: P) {
    note(list, What::Root, (INDEX == 29) as u8, 0, [signature as u64, 0, 0]);
    original!(INDEX, (P, P) -> (), (list, signature));
}

/// Tables and buffers. The odd functions are the ones for compute shaders.
unsafe extern "system" fn argument<const INDEX: usize>(list: P, parameter: u32, value: u64) {
    note(list, What::Argument, (INDEX % 2) as u8, parameter, [value, INDEX as u64, 0]);
    original!(INDEX, (P, u32, u64) -> (), (list, parameter, value));
}

unsafe extern "system" fn constants<const INDEX: usize>(list: P, parameter: u32, count: u32, data: *const u32, at: u32) {
    // SAFETY: the caller's numbers.
    let get = |i: u32| if i < count { unsafe { data.add(i as usize).read_unaligned() } } else { 0 };
    note(list, What::Constants, (INDEX % 2) as u8, parameter, [pair(count, at), pair(get(0), get(1)), pair(get(2), get(3))]);
    original!(INDEX, (P, u32, u32, *const u32, u32) -> (), (list, parameter, count, data, at));
}

unsafe extern "system" fn indices(list: P, view: *const D3D12_INDEX_BUFFER_VIEW) {
    // SAFETY: the caller's description, or none.
    let v = unsafe { view.as_ref() }.copied().unwrap_or_default();
    note(list, What::Indices, 0, v.SizeInBytes, [v.BufferLocation, v.Format.0 as u64, 0]);
    original!(43, (P, *const D3D12_INDEX_BUFFER_VIEW) -> (), (list, view));
}

unsafe extern "system" fn vertices(list: P, first: u32, count: u32, views: *const D3D12_VERTEX_BUFFER_VIEW) {
    for i in 0..count.min(4) {
        // SAFETY: the caller's array, or none.
        let v = if views.is_null() { Default::default() } else { unsafe { *views.add(i as usize) } };
        note(list, What::Vertices, 0, first + i, [v.BufferLocation, pair(v.SizeInBytes, v.StrideInBytes), 0]);
    }
    original!(44, (P, u32, u32, *const D3D12_VERTEX_BUFFER_VIEW) -> (), (list, first, count, views));
}

unsafe extern "system" fn targets(list: P, count: u32, all: *const u64, single: i32, depth: *const u64) {
    // SAFETY: the caller's arrays.
    unsafe {
        let first = if count > 0 && !all.is_null() { all.read() } else { 0 };
        note(list, What::Targets, single as u8, count, [first, if depth.is_null() { 0 } else { depth.read() }, 0]);
    }
    original!(46, (P, u32, *const u64, i32, *const u64) -> (), (list, count, all, single, depth));
}

unsafe extern "system" fn clear_depth(list: P, handle: P, flags: u32, depth: f32, stencil: u8, count: u32, areas: P) {
    work(list, What::ClearDepth, 0, flags, [handle as u64, u64::from(depth.to_bits()), u64::from(count)], || {
        original!(47, (P, P, u32, f32, u8, u32, P) -> (), (list, handle, flags, depth, stencil, count, areas))
    });
}

unsafe extern "system" fn clear_target(list: P, handle: P, color: P, count: u32, areas: P) {
    work(list, What::ClearTarget, 0, count, [handle as u64, 0, 0], || original!(48, (P, P, P, u32, P) -> (), (list, handle, color, count, areas)));
}

unsafe extern "system" fn clear_uint(list: P, gpu: P, cpu: P, thing: P, values: P, count: u32, areas: P) {
    work(list, What::ClearUint, 1, count, [thing as u64, gpu as u64, 0], || original!(49, (P, P, P, P, P, u32, P) -> (), (list, gpu, cpu, thing, values, count, areas)));
}

unsafe extern "system" fn clear_float(list: P, gpu: P, cpu: P, thing: P, values: P, count: u32, areas: P) {
    work(list, What::ClearFloat, 1, count, [thing as u64, gpu as u64, 0], || original!(50, (P, P, P, P, P, u32, P) -> (), (list, gpu, cpu, thing, values, count, areas)));
}

unsafe extern "system" fn query_begin(list: P, heap: P, kind: i32, index: u32) {
    note(list, What::QueryBegin, 0, kind as u32, [heap as u64, u64::from(index), 0]);
    original!(52, (P, P, i32, u32) -> (), (list, heap, kind, index));
}

unsafe extern "system" fn query_end(list: P, heap: P, kind: i32, index: u32) {
    note(list, What::QueryEnd, 0, kind as u32, [heap as u64, u64::from(index), 0]);
    original!(53, (P, P, i32, u32) -> (), (list, heap, kind, index));
}

unsafe extern "system" fn query_resolve(list: P, heap: P, kind: i32, first: u32, count: u32, to: P, at: u64) {
    work(list, What::ResolveQuery, 0, kind as u32, [heap as u64, pair(first, count), to as u64], || {
        original!(54, (P, P, i32, u32, u32, P, u64) -> (), (list, heap, kind, first, count, to, at))
    });
}

unsafe extern "system" fn predicate(list: P, buffer: P, at: u64, how: i32) {
    note(list, What::Predicate, 0, how as u32, [buffer as u64, at, 0]);
    original!(55, (P, P, u64, i32) -> (), (list, buffer, at, how));
}

unsafe extern "system" fn indirect(list: P, how: P, most: u32, arguments: P, at: u64, count: P, count_at: u64) {
    work(list, What::Indirect, 0, most, [arguments as u64, at, count as u64], || {
        original!(59, (P, P, u32, P, u64, P, u64) -> (), (list, how, most, arguments, at, count, count_at))
    });
}

unsafe extern "system" fn build(list: P, what: P, count: u32, more: P) {
    work(list, What::Build, 1, count, [0; 3], || original!(72, (P, P, u32, P) -> (), (list, what, count, more)));
}

unsafe extern "system" fn state_object(list: P, object: P) {
    note(list, What::StateObject, 1, 0, [object as u64, 0, 0]);
    original!(75, (P, P) -> (), (list, object));
}

unsafe extern "system" fn rays(list: P, desc: *const D3D12_DISPATCH_RAYS_DESC) {
    // SAFETY: the caller's description.
    let d = unsafe { &*desc };
    work(list, What::Rays, 1, 0, [u64::from(d.Width), u64::from(d.Height), u64::from(d.Depth)], || original!(76, (P, *const D3D12_DISPATCH_RAYS_DESC) -> (), (list, desc)));
}

unsafe extern "system" fn barriers(list: P, groups: u32, all: P) {
    work(list, What::Barriers, 0, groups, [0; 3], || original!(80, (P, u32, P) -> (), (list, groups, all)));
}

/// The first place in this call that belongs to neither this file nor Direct3D.
fn caller() -> String {
    let mut frames = [std::ptr::null_mut(); 16];
    // SAFETY: room for as many frames as it is told.
    let count = unsafe { RtlCaptureStackBackTrace(1, &mut frames, None) } as usize;
    let places = frames[..count].iter().map(|f| crate::crash::place(*f as usize));
    places.into_iter().find(|p| !p.starts_with("probe") && !p.starts_with("d3d12")).unwrap_or_default()
}

/// # Safety
/// A shader's code as it is handed over.
unsafe fn code<'a>(b: &D3D12_SHADER_BYTECODE) -> &'a [u8] {
    if b.pShaderBytecode.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(b.pShaderBytecode.cast(), b.BytecodeLength) } }
}

fn name(pipeline: P, shaders: [&[u8]; 3]) {
    let mut text = String::new();
    for (kind, data) in ["VS", "PS", "CS"].iter().zip(shaders).filter(|(_, d)| !d.is_empty()) {
        let sum = data.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3));
        let _ = write!(text, "{kind} {} ({}b {sum:016x}) ", shader::name(data).unwrap_or_else(|| "no name".into()), data.len());
    }
    if text.contains("no name") {
        let _ = write!(text, "made by {}", caller());
    }
    lock(&NAMES).insert(pipeline, text);
}

unsafe extern "system" fn create_graphics(device: P, desc: *const D3D12_GRAPHICS_PIPELINE_STATE_DESC, id: P, out: *mut P) -> i32 {
    // SAFETY: the caller's description, and the pipeline that was made of it.
    unsafe {
        let f: unsafe extern "system" fn(P, *const D3D12_GRAPHICS_PIPELINE_STATE_DESC, P, *mut P) -> i32 = transmute(CREATE[0].load(Relaxed));
        let result = f(device, desc, id, out);
        if result >= 0 && !out.is_null() {
            name(*out, [code(&(*desc).VS), code(&(*desc).PS), &[]]);
        }
        result
    }
}

unsafe extern "system" fn create_compute(device: P, desc: *const D3D12_COMPUTE_PIPELINE_STATE_DESC, id: P, out: *mut P) -> i32 {
    // SAFETY: as above.
    unsafe {
        let f: unsafe extern "system" fn(P, *const D3D12_COMPUTE_PIPELINE_STATE_DESC, P, *mut P) -> i32 = transmute(CREATE[1].load(Relaxed));
        let result = f(device, desc, id, out);
        if result >= 0 && !out.is_null() {
            name(*out, [&[], &[], code(&(*desc).CS)]);
        }
        result
    }
}

unsafe extern "system" fn create_stream(device: P, desc: *const D3D12_PIPELINE_STATE_STREAM_DESC, id: P, out: *mut P) -> i32 {
    // SAFETY: as above; the parser stays inside of the description.
    unsafe {
        let f: unsafe extern "system" fn(P, *const D3D12_PIPELINE_STATE_STREAM_DESC, P, *mut P) -> i32 = transmute(CREATE[2].load(Relaxed));
        let result = f(device, desc, id, out);
        if result >= 0 && !out.is_null() {
            let base = (*desc).pPipelineStateSubobjectStream.cast::<u8>();
            let mut found: [&[u8]; 3] = [&[]; 3];
            for (kind, at) in shader::stream(std::slice::from_raw_parts(base, (*desc).SizeInBytes)) {
                let slot = match kind {
                    1 => 0,
                    2 => 1,
                    6 => 2,
                    _ => continue,
                };
                found[slot] = code(&base.add(at).cast::<D3D12_SHADER_BYTECODE>().read_unaligned());
            }
            name(*out, found);
        }
        result
    }
}

pub fn device(device: &ID3D12Device) {
    let Some(limit) = limit() else { return };
    if ORIGINALS[9].load(Relaxed) != 0 {
        return;
    }
    if let Err(e) = follow(device) {
        return log!("crumbs: {e}");
    }
    log!("crumbs: every list leaves numbers, a report comes after {limit} s without a step");
    std::thread::spawn(move || watch(Duration::from_secs_f32(limit)));
}

fn follow(device: &ID3D12Device) -> windows::core::Result<()> {
    let hooks: [(usize, usize); 42] = [
        (9, close as *const () as usize),
        (10, reset as *const () as usize),
        (12, draw as *const () as usize),
        (13, draw_indexed as *const () as usize),
        (14, dispatch as *const () as usize),
        (15, copy_buffer as *const () as usize),
        (16, copy_texture as *const () as usize),
        (17, copy_resource as *const () as usize),
        (19, resolve as *const () as usize),
        (20, topology as *const () as usize),
        (21, view as *const () as usize),
        (22, scissor as *const () as usize),
        (25, pipeline as *const () as usize),
        (26, barrier as *const () as usize),
        (28, heaps as *const () as usize),
        (29, root::<29> as *const () as usize),
        (30, root::<30> as *const () as usize),
        (31, argument::<31> as *const () as usize),
        (32, argument::<32> as *const () as usize),
        (35, constants::<35> as *const () as usize),
        (36, constants::<36> as *const () as usize),
        (37, argument::<37> as *const () as usize),
        (38, argument::<38> as *const () as usize),
        (39, argument::<39> as *const () as usize),
        (40, argument::<40> as *const () as usize),
        (41, argument::<41> as *const () as usize),
        (42, argument::<42> as *const () as usize),
        (43, indices as *const () as usize),
        (44, vertices as *const () as usize),
        (46, targets as *const () as usize),
        (47, clear_depth as *const () as usize),
        (48, clear_target as *const () as usize),
        (49, clear_uint as *const () as usize),
        (50, clear_float as *const () as usize),
        (52, query_begin as *const () as usize),
        (53, query_end as *const () as usize),
        (54, query_resolve as *const () as usize),
        (55, predicate as *const () as usize),
        (59, indirect as *const () as usize),
        (72, build as *const () as usize),
        (75, state_object as *const () as usize),
        (76, rays as *const () as usize),
    ];
    // SAFETY: plain calls; the indices are those of ID3D12Device2 and ID3D12GraphicsCommandList7, which every list object here has.
    unsafe {
        let mut buffer: Option<ID3D12Resource> = None;
        device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: (PLACES * STEP) as u64,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            },
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &mut buffer,
        )?;
        let buffer = buffer.ok_or_else(windows::core::Error::empty)?;
        let mut memory = std::ptr::null_mut();
        buffer.Map(0, None, Some(&mut memory))?;
        BUFFER[0].store(buffer.GetGPUVirtualAddress(), Relaxed);
        BUFFER[1].store(memory as u64, Relaxed);
        // It is needed until the game ends.
        std::mem::forget(buffer);

        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
        let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
        list.Close()?;
        list.cast::<ID3D12GraphicsCommandList2>()?;
        for (slot, (index, detour)) in [(10, create_graphics as *const () as usize), (11, create_compute as *const () as usize), (47, create_stream as *const () as usize)].into_iter().enumerate() {
            CREATE[slot].store(device.as_raw().cast::<*const usize>().read().add(index).read(), Relaxed);
            hook::method(device.as_raw(), index, detour);
        }
        let place = |index: usize| list.as_raw().cast::<*const usize>().read().add(index).read();
        let newest = list.cast::<ID3D12GraphicsCommandList7>().is_ok().then_some((80, barriers as *const () as usize));
        for (index, detour) in hooks.into_iter().chain(newest) {
            ORIGINALS[index].store(place(index), Relaxed);
            hook::method(list.as_raw(), index, detour);
        }
    }
    Ok(())
}

const MOST: usize = 400;

/// How much one frame draws: corners times copies, and its largest draws with their pipelines.
#[derive(Default, Clone)]
struct Amount {
    frame: u32,
    draws: u32,
    corners: u64,
    /// The largest number of groups of one dispatch, and the bytes of the largest copy.
    groups: u64,
    bytes: u64,
    largest: Vec<(u64, u64, P)>,
}
/// The largest dispatch and copy since the last question.
static LARGEST: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static NOW: Mutex<Amount> = Mutex::new(Amount { frame: 0, draws: 0, corners: 0, groups: 0, bytes: 0, largest: Vec::new() });
/// The last frames, the one that drew the most, and the newest one.
static AMOUNTS: LazyLock<Mutex<(VecDeque<u64>, Amount, Amount)>> = LazyLock::new(Default::default);

fn count(events: &[Event]) {
    let mut now = lock(&NOW);
    let mut pipeline = 0;
    for e in events {
        match e.what {
            What::Pipeline => pipeline = e.a[0] as P,
            What::Dispatch => now.groups = now.groups.max(e.a[0].saturating_mul(e.a[1]).saturating_mul(e.a[2])),
            What::CopyBuffer => now.bytes = now.bytes.max(e.a[2]),
            What::Draw | What::DrawIndexed => {
                let corners = (e.a[0] >> 32) * (e.a[0] & 0xFFFF_FFFF);
                now.draws += 1;
                now.corners = now.corners.saturating_add(corners);
                if now.largest.len() < MOST || now.largest[MOST - 1].0 < corners {
                    let at = now.largest.partition_point(|l| l.0 >= corners);
                    now.largest.insert(at, (corners, e.a[0], pipeline));
                    now.largest.truncate(MOST);
                }
            }
            _ => {}
        }
    }
}

/// How much the frames draw, and the one with the most.
fn amounts() -> String {
    let mut a = lock(&AMOUNTS);
    let list: Vec<String> = a.0.iter().map(|c| c.to_string()).collect();
    let _ = std::fs::write(crate::io::folder().join("amounts.txt"), list.join("\n"));
    let mut last: Vec<u64> = a.0.iter().copied().collect();
    last.sort();
    let most = &a.1;
    let mut out = format!(
        "corners per frame: median {} k, most {} k in frame {} with {} draws; largest dispatch {} groups, largest copy {} kB",
        last.get(last.len() / 2).unwrap_or(&0) / 1000, most.corners / 1000, most.frame, most.draws, LARGEST[0].swap(0, Relaxed), LARGEST[1].swap(0, Relaxed) / 1000,
    );
    let mut file = String::new();
    for (name, amount) in [("most", most), ("last", &a.2)] {
        for (_, counts, pipeline) in &amount.largest {
            let _ = writeln!(file, "{name} {} {} {}", counts >> 32, *counts as u32, pipeline_name(*pipeline));
        }
    }
    let _ = std::fs::write(crate::io::folder().join("draws.txt"), file);
    for (corners, counts, pipeline) in most.largest.iter().take(5) {
        let _ = write!(out, "\n  {} k = {} x {} {}", corners / 1000, counts >> 32, *counts as u32, pipeline_name(*pipeline));
    }
    // The next question is about what comes after this one.
    *a = Default::default();
    out
}

pub fn before_execute(queue: P, lists: &[Option<ID3D12CommandList>]) {
    if ORIGINALS[9].load(Relaxed) == 0 {
        return;
    }
    for list in lists.iter().flatten() {
        let kept = lock(&LISTS).get(&(list.as_raw() as usize)).copied();
        if let Some(kept) = kept {
            // SAFETY: never freed; a closed list has nobody who records it.
            let r = unsafe { &mut *(kept as *mut Recording) };
            if r.follows && r.events.is_empty() {
                KEPT[r.place as usize].store(true, Relaxed);
            }
            count(&r.events);
            r.put_away(queue, true);
        }
    }
}

pub fn present() {
    let frame = FRAME.fetch_add(1, Relaxed);
    if ORIGINALS[9].load(Relaxed) == 0 {
        return;
    }
    let mut now = std::mem::take(&mut *lock(&NOW));
    now.frame = frame;
    LARGEST[0].fetch_max(now.groups, Relaxed);
    LARGEST[1].fetch_max(now.bytes, Relaxed);
    let mut amounts = lock(&AMOUNTS);
    amounts.0.push_back(now.corners);
    if amounts.0.len() > 600 {
        amounts.0.pop_front();
    }
    if now.corners > amounts.1.corners {
        amounts.1 = now.clone();
    }
    amounts.2 = now;
}

fn watch(limit: Duration) {
    let mut before = (0, [0; 2]);
    let mut since = Instant::now();
    let mut told = false;
    // When the last list was submitted that each queue has finished.
    let mut finished: HashMap<P, Instant> = HashMap::new();
    loop {
        std::thread::sleep(Duration::from_millis(20));
        let mut flights = lock(&FLIGHTS);
        let mut done = lock(&DONE);
        let mut i = 0;
        while i < flights.len() {
            let f = &flights[i];
            // Lists that nobody was seen to submit and that the card never began are forgotten after a while, and so are those
            // whose place was needed again.
            let lost = OWNERS[f.place as usize].load(Relaxed) != f.number;
            let whole = read(f.place)[1] == f.last;
            if whole && !lost {
                let last = finished.entry(f.queue).or_insert(f.since);
                *last = f.since.max(*last);
            }
            // A queue works in order. If it is done with later ones, somebody else has written to this place.
            let passed = f.since.elapsed().as_millis() > 500 && finished.get(&f.queue).is_some_and(|last| *last > f.since);
            PASSED.fetch_add(u32::from(passed && !whole && !lost && f.seen), Relaxed);
            let over = lost || whole || passed || !f.seen && f.since.elapsed().as_secs() > 1 && read(f.place)[0] == 0;
            if over && let Some(f) = flights.remove(i) {
                done.push_back(f);
                if done.len() > 6 && let Some(old) = done.pop_front() {
                    let mut spare = lock(&SPARE);
                    if spare.len() < 512 {
                        spare.push(old.events);
                    }
                }
            } else {
                i += 1;
            }
        }
        // The first list that the card has begun.
        let now = flights.iter().map(|f| (f.place, read(f.place))).find(|(_, [come, _])| *come > 0).unwrap_or_default();
        if now != before || now == Default::default() {
            if told {
                log!("crumbs: the card goes on after {:.1} s", since.elapsed().as_secs_f32());
            }
            (before, since, told) = (now, Instant::now(), false);
            continue;
        }
        if since.elapsed() < limit || told {
            continue;
        }
        told = true;
        let n = REPORTS.fetch_add(1, Relaxed);
        if n >= 20 {
            continue;
        }
        let text = describe(&flights, &done, since.elapsed());
        drop((flights, done));
        let path = crate::io::folder().join(format!("hang-{n}.txt"));
        if let Ok(mut file) = std::fs::File::create(&path) {
            let _ = file.write_all(text.as_bytes());
            let _ = file.sync_all();
        }
        log!("THE CARD STANDS STILL: {}", text.lines().find(|l| l.contains("<=")).unwrap_or("see hang file").trim());
        elden_common::log::flush();
    }
}

fn describe(flights: &VecDeque<Flight>, done: &VecDeque<Flight>, still: Duration) -> String {
    let mut out = String::new();
    let seconds = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    let _ = writeln!(out, "no step for {:.2} s, now {seconds:.2}, frame {}, {} lists under way", still.as_secs_f32(), FRAME.load(Relaxed), flights.len());
    for f in done {
        let _ = writeln!(out, "done: queue {:x} list {:x} frame {} with {} entries, submitted {:.2} s ago", f.queue, f.list, f.frame, f.events.len(), f.since.elapsed().as_secs_f32());
    }
    let mut shown = 0;
    let mut waiting = 0;
    for f in flights {
        let [come, finished] = read(f.place);
        if come == 0 {
            waiting += 1;
            if waiting > 40 {
                continue;
            }
        }
        let _ = writeln!(
            out, "\n== queue {:x} list {:x} frame {}, submitted {:.2} s ago{}: come to {come}, done with {finished} of {}",
            f.queue, f.list, f.frame, f.since.elapsed().as_secs_f32(), if f.seen { "" } else { " (never seen)" }, f.events.len(),
        );
        if come > 0 && shown < SHOWN {
            shown += 1;
            place(&mut out, &f.events, come as usize, finished as usize);
        }
    }
    out
}

/// What was set when a command was given.
#[derive(Default, Clone)]
struct State {
    pipeline: u64,
    roots: [u64; 2],
    arguments: [BTreeMap<u32, (u64, u64)>; 2],
    constants: [BTreeMap<u32, [u64; 3]>; 2],
    others: BTreeMap<String, String>,
}

impl State {
    fn follow(&mut self, e: &Event) {
        let side = usize::from(e.side);
        let halves = |v: u64| [(v >> 32) as u32, v as u32];
        let floats = |v: u64| halves(v).map(f32::from_bits);
        let mut set = |name: &str, value: String| _ = self.others.insert(name.into(), value);
        match e.what {
            What::Pipeline | What::StateObject => self.pipeline = e.a[0],
            What::Root => {
                self.roots[side] = e.a[0];
                self.arguments[side].clear();
                self.constants[side].clear();
            }
            What::Argument => _ = self.arguments[side].insert(e.number, (e.a[0], e.a[1])),
            What::Constants => _ = self.constants[side].insert(e.number, e.a),
            What::Topology => set("topology", e.number.to_string()),
            What::View => set("view", format!("{:?} from {:?} depth {:?}", floats(e.a[0]), floats(e.a[1]), floats(e.a[2]))),
            What::Scissor => set("scissor", format!("{:?} to {:?}", halves(e.a[0]).map(|v| v as i32), halves(e.a[1]).map(|v| v as i32))),
            What::Heaps => set("heaps", format!("{:x} {:x}", e.a[0], e.a[1])),
            What::Indices => set("indices", format!("{:x} of {} bytes, format {}", e.a[0], e.number, e.a[1])),
            What::Vertices => set(&format!("vertices {}", e.number), format!("{:x} of {} bytes in steps of {}", e.a[0], halves(e.a[1])[0], halves(e.a[1])[1])),
            What::Targets => set("targets", format!("{} at {:x}, depth {:x}", e.number, e.a[0], e.a[1])),
            What::Predicate => set("only if", format!("{:x}+{} {}", e.a[0], e.a[1], e.number)),
            What::QueryBegin => set("counted in", format!("{:x} [{}]", e.a[0], e.a[1])),
            What::QueryEnd => _ = self.others.remove("counted in"),
            _ => {}
        }
    }

    fn text(&self, side: usize) -> String {
        let mut out = format!("      root {:x}", self.roots[side]);
        for (k, v) in &self.others {
            let _ = write!(out, "\n      {k}: {v}");
        }
        for (k, [size, a, b]) in &self.constants[side] {
            let _ = write!(out, "\n      constants {k}: {} from {}: {a:016x} {b:016x}", size >> 32, *size as u32);
        }
        for (k, (value, kind)) in &self.arguments[side] {
            let kind = ["table", "table", "", "", "", "", "constants", "constants", "read", "read", "write", "write"].get(*kind as usize - 31).unwrap_or(&"");
            let _ = write!(out, "\n      parameter {k}: {kind} {value:x} {}", crate::capture::explain(*value));
        }
        out
    }
}

fn words(e: &Event) -> String {
    let halves = |v: u64| ((v >> 32) as u32, v as u32);
    match e.what {
        What::Draw => format!("draw {:?} from {:?}", halves(e.a[0]), halves(e.a[1])),
        What::DrawIndexed => format!("draw indexed {:?} from {:?} {}", halves(e.a[0]), halves(e.a[1]), e.a[2]),
        What::Dispatch | What::Rays => format!("{:?} {}x{}x{}", e.what, e.a[0], e.a[1], e.a[2]),
        What::Barrier => format!("{} barriers, first {} {:x?} flags {}", e.number, crate::capture::thing(e.a[0] as usize), halves(e.a[1]), e.a[2]),
        What::CopyBuffer | What::CopyTexture | What::CopyResource | What::Resolve => {
            format!("{:?} {} <- {} {:x}", e.what, crate::capture::thing(e.a[0] as usize), crate::capture::thing(e.a[1] as usize), e.a[2])
        }
        w => format!("{w:?} {} {:x?}", e.number, e.a),
    }
}

/// The commands around the place where the card is, and everything that is set for those it hasn't finished.
fn place(out: &mut String, events: &[Event], come: usize, finished: usize) {
    let mut state = State::default();
    let mut detailed = 0;
    // Nothing is begun and unfinished: then it is on the way to the next command.
    let next = events.iter().enumerate().skip(finished).find(|(_, e)| e.what.is_work()).map_or(0, |(i, _)| i + 1);
    let come = come.max(next);
    for (i, e) in events.iter().enumerate().map(|(i, e)| (i + 1, e)) {
        state.follow(e);
        if !e.what.is_work() || i + 60 < finished || i > come + 6 {
            continue;
        }
        let name = match e.what {
            What::Draw | What::DrawIndexed | What::Dispatch | What::Indirect | What::Rays => pipeline_name(state.pipeline as usize),
            _ => String::new(),
        };
        let mark = match i {
            _ if i <= finished => "done",
            _ if i <= come => "  <=",
            _ => "    ",
        };
        let _ = writeln!(out, "  {mark} {i}: {} {name}", words(e));
        if i > finished && i <= come && detailed < 6 {
            detailed += 1;
            let _ = writeln!(out, "{}", state.text(usize::from(e.side)));
        }
    }
}

fn pipeline_name(pipeline: P) -> String {
    let known = lock(&NAMES).get(&pipeline).cloned().unwrap_or_else(|| format!("?{pipeline:x} "));
    let given = if pipeline != 0 && known.contains("no name") { crate::capture::given_name(pipeline) } else { None };
    format!("{known}{}", given.map(|g| format!(" called {g}")).unwrap_or_default())
}

/// For the command `crumbs`: how many lists and numbers there were, and what is under way.
pub fn counts() -> String {
    let flights = lock(&FLIGHTS);
    let begun = flights.iter().filter(|f| read(f.place)[0] > 0).count();
    let unseen = flights.iter().filter(|f| !f.seen).count();
    let amounts = amounts();
    format!("{} lists, {} numbers, {} under way ({begun} begun, {unseen} never seen), {} reports\n{amounts}", NEXT.load(Relaxed), MARKS.load(Relaxed), flights.len(), REPORTS.load(Relaxed))
}
