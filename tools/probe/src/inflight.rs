//! Looks whether everything that a command list needs stays as it is until the graphics card has read it: descriptors,
//! constants, indices, corners, what is copied out of memory of the processor, and the pipelines.
//!
//! `x "inflight MS"` holds every submission back for that long, as on a card that has fallen behind. Right before one may go, all
//! of it is compared with what it was when the list was handed over. What differs would have been read wrong, or half written.
//! Needs `ELDEN_CAPTURE=1` and `ELDEN_EARLY=1`.
use std::{
    collections::HashSet,
    sync::{Condvar, atomic::AtomicU64},
    time::{Duration, Instant},
};

use super::*;

/// How long a submission is held back, in ms. 0: nothing is looked at.
static LAG: AtomicU32 = AtomicU32::new(0);
static OPEN: LazyLock<Mutex<HashMap<usize, Recording>>> = LazyLock::new(Default::default);
static FLIGHTS: Mutex<VecDeque<Flight>> = Mutex::new(VecDeque::new());
static NEWS: Condvar = Condvar::new();
static FENCE: Mutex<Option<(ID3D12Fence, u64)>> = Mutex::new(None);
/// Pipelines of submissions that are held back: how many of those use it.
static FLYING: LazyLock<Mutex<HashMap<usize, u32>>> = LazyLock::new(Default::default);
static FOUND: LazyLock<Mutex<BTreeMap<String, (u32, String)>>> = LazyLock::new(Default::default);
/// Submissions, descriptors, blocks of memory, and bytes that were looked at.
static LOOKED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// The most corners that the indices of one draw reach over.
static LONGEST: AtomicU64 = AtomicU64::new(0);
static RELEASE_PIPELINE: AtomicUsize = AtomicUsize::new(0);

/// More of a block isn't looked at.
const MOST: u64 = 1 << 16;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Use {
    /// Where the card finds a descriptor.
    Place(u64),
    Memory(u64, u32),
}

#[derive(Default)]
struct Recording {
    pipeline: usize,
    roots: [usize; 2],
    arguments: [HashMap<u32, u64>; 2],
    /// What for: the pipeline, or 0 and a word.
    uses: HashMap<Use, (usize, &'static str)>,
    pipelines: HashSet<usize>,
    /// Address and size of an index.
    indices: (u64, u64),
    /// Address and size of a corner, of the first stream.
    corners: (u64, u64),
    draws: HashSet<Draw>,
}

/// Which corners it needs only its indices say, and those may be written later than the call.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Draw {
    indices: (u64, u64),
    count: u64,
    corners: (u64, u64),
    base: i64,
    pipeline: usize,
}

struct Flight {
    due: Instant,
    number: u64,
    places: Vec<(u64, Descriptor, usize)>,
    /// Address, start and length in `bytes`, what for.
    blocks: Vec<(u64, usize, usize, (usize, &'static str))>,
    bytes: Vec<u8>,
    pipelines: Vec<usize>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn on() -> bool {
    LAG.load(Relaxed) > 0
}

pub fn begin(list: usize, pipeline: usize) {
    if on() {
        lock(&OPEN).insert(list, Recording { pipeline, ..Default::default() });
    }
}

fn with(list: usize, work: impl FnOnce(&mut Recording)) {
    if on()
        && let Some(r) = lock(&OPEN).get_mut(&list)
    {
        work(r);
    }
}

pub fn root(list: usize, side: usize, root: usize) {
    with(list, |r| {
        r.roots[side] = root;
        r.arguments[side].clear();
    });
}

pub fn argument(list: usize, side: usize, parameter: u32, value: u64) {
    with(list, |r| _ = r.arguments[side].insert(parameter, value));
}

pub fn pipeline(list: usize, pipeline: usize) {
    with(list, |r| r.pipeline = pipeline);
}

pub fn indices(list: usize, address: u64, size: u64) {
    with(list, |r| r.indices = (address, size));
}

pub fn corners(list: usize, address: u64, size: u64) {
    with(list, |r| r.corners = (address, size));
}

pub fn draws(list: usize, first: u32, count: u32) {
    with(list, |r| {
        let (address, size) = r.corners;
        if address != 0 && size * count as u64 > 0 {
            r.uses.insert(Use::Memory(address + first as u64 * size, (count as u64 * size).min(MOST) as u32), (r.pipeline, "corners"));
        }
    });
}

pub fn draws_indexed(list: usize, first: u32, count: u32, base: i32) {
    with(list, |r| {
        let (address, size) = r.indices;
        if address != 0 && count > 0 {
            r.draws.insert(Draw { indices: (address + first as u64 * size, size), count: count as u64, corners: r.corners, base: base as i64, pipeline: r.pipeline });
        }
    });
}

/// Sources of copies.
pub fn memory(list: usize, address: u64, size: u64, what: &'static str) {
    if address != 0 && size > 0 {
        with(list, |r| _ = r.uses.insert(Use::Memory(address, size.min(MOST) as u32), (0, what)));
    }
}

/// A draw or a dispatch: what its shaders name is needed.
pub fn drawn(list: usize, compute: bool) {
    with(list, |r| {
        let w = world();
        let Some(p) = w.pipelines.get(&r.pipeline) else { return };
        r.pipelines.insert(r.pipeline);
        let side = usize::from(compute);
        let Some(root) = w.roots.get(&r.roots[side]) else { return };
        let stages: &[(u32, &Registers)] = if compute { &[(0, &p.vertex)] } else { &[(1, &p.vertex), (5, &p.pixel)] };
        for (stage, registers) in stages {
            for (letter, register, _) in registers.0.iter().filter(|r| r.0 != 's') {
                let used = match root.place(*stage, *letter, *register) {
                    Some(Place::Table { parameter, offset }) => {
                        r.arguments[side].get(&parameter).map(|a| Use::Place(a + offset as u64 * INCREMENTS[0].load(Relaxed) as u64))
                    }
                    Some(Place::Address { parameter }) if *letter != 'u' => r.arguments[side].get(&parameter).map(|a| Use::Memory(*a, 256)),
                    _ => None,
                };
                if let Some(used) = used {
                    r.uses.insert(used, (r.pipeline, "shader"));
                }
            }
        }
    });
}

impl World {
    fn visible(&self) -> Vec<(u64, u64, &[Descriptor])> {
        let step = INCREMENTS[0].load(Relaxed) as u64;
        self.heaps.values().filter(|h| h.gpu != 0).map(|h| (h.gpu, h.gpu + h.slots.len() as u64 * step, &h.slots[..])).collect()
    }

    /// The bytes themselves, as long as the processor can see them.
    fn bytes(&self, address: u64, size: u32) -> Option<&[u8]> {
        let (b, at) = self.buffer(address).filter(|(b, _)| b.cpu != 0)?;
        let size = (size as u64).min(b.size - at) as usize;
        // SAFETY: an upload buffer that is mapped; it lives at least until the list that uses it is done.
        Some(unsafe { std::slice::from_raw_parts((b.cpu + at as usize) as *const u8, size) })
    }
}

fn at(visible: &[(u64, u64, &[Descriptor])], place: u64) -> Option<Descriptor> {
    let (start, _, slots) = visible.iter().find(|(start, end, _)| (*start..*end).contains(&place))?;
    slots.get(((place - start) / INCREMENTS[0].load(Relaxed) as u64) as usize).copied()
}

fn same(a: &Descriptor, b: &Descriptor) -> bool {
    (a.kind, a.what, a.size, a.format) == (b.kind, b.what, b.size, b.format)
}

/// Before the lists go to the queue. From here on nothing of theirs may change.
pub fn submitted(queue: &ID3D12CommandQueue, lists: &[Option<ID3D12CommandList>]) {
    if !on() {
        return;
    }
    let recordings: Vec<Recording> = {
        let mut open = lock(&OPEN);
        lists.iter().flatten().filter_map(|l| open.remove(&(l.as_raw() as usize))).collect()
    };
    let mut flight = Flight { due: Instant::now(), number: 0, places: Vec::new(), blocks: Vec::new(), bytes: Vec::new(), pipelines: Vec::new() };
    {
        let w = world();
        let visible = w.visible();
        let mut done = HashSet::new();
        for r in &recordings {
            flight.pipelines.extend(&r.pipelines);
            let mut uses = r.uses.clone();
            for d in &r.draws {
                let Some(bytes) = w.bytes(d.indices.0, (d.count * d.indices.1).min(MOST * 4) as u32) else { continue };
                uses.insert(Use::Memory(d.indices.0, bytes.len().min(MOST as usize) as u32), (d.pipeline, "indices"));
                let (mut least, mut most) = (u32::MAX, 0);
                let mut add = |i: u32, end: u32| {
                    if i != end {
                        (least, most) = (least.min(i), most.max(i));
                    }
                };
                if d.indices.1 == 2 {
                    bytes.chunks_exact(2).for_each(|b| add(u16::from_le_bytes([b[0], b[1]]) as u32, 0xFFFF));
                } else {
                    bytes.chunks_exact(4).for_each(|b| add(u32::from_le_bytes(b.try_into().unwrap()), u32::MAX));
                }
                if least <= most && d.corners.0 != 0 && d.corners.1 > 0 {
                    let from = d.corners.0.wrapping_add_signed((d.base + least as i64) * d.corners.1 as i64);
                    uses.insert(Use::Memory(from, ((most - least + 1) as u64 * d.corners.1).min(MOST) as u32), (d.pipeline, "corners by index"));
                    LONGEST.fetch_max((most - least + 1) as u64, Relaxed);
                }
            }
            for (used, why) in &uses {
                let block = match *used {
                    Use::Place(place) => {
                        let Some(d) = at(&visible, place) else { continue };
                        flight.places.push((place, d, why.0));
                        if d.kind != b'b' {
                            continue;
                        }
                        (d.what, d.size)
                    }
                    Use::Memory(address, size) => (address, size),
                };
                if done.insert(block)
                    && let Some(bytes) = w.bytes(block.0, block.1)
                {
                    flight.blocks.push((block.0, flight.bytes.len(), bytes.len(), *why));
                    flight.bytes.extend_from_slice(bytes);
                }
            }
        }
    }
    LOOKED[0].fetch_add(1, Relaxed);
    LOOKED[1].fetch_add(flight.places.len() as u64, Relaxed);
    LOOKED[2].fetch_add(flight.blocks.len() as u64, Relaxed);
    LOOKED[3].fetch_add(flight.bytes.len() as u64, Relaxed);
    let mut flying = lock(&FLYING);
    flight.pipelines.iter().for_each(|p| *flying.entry(*p).or_default() += 1);
    drop(flying);
    let mut fence = lock(&FENCE);
    let Some((fence, number)) = fence.as_mut() else { return };
    *number += 1;
    flight.number = *number;
    flight.due = Instant::now() + Duration::from_millis(LAG.load(Relaxed) as u64);
    // SAFETY: plain call. The thread below lets it go on.
    let _ = unsafe { queue.Wait(&*fence, *number) };
    lock(&FLIGHTS).push_back(flight);
    NEWS.notify_one();
}

fn found(kind: String, example: impl FnOnce() -> String) {
    let mut found = lock(&FOUND);
    match found.get_mut(&kind) {
        Some(f) => f.0 += 1,
        None => _ = found.insert(kind, (1, example())),
    }
}

fn compare(f: &Flight) {
    let w = world();
    let name = |p: usize| match w.pipelines.get(&p) {
        Some(p) => p.name.rsplit('\\').next().unwrap_or_default().to_owned(),
        None => String::new(),
    };
    let visible = w.visible();
    for (place, was, pipeline) in &f.places {
        if let Some(is) = at(&visible, *place).filter(|is| !same(was, is)) {
            found(format!("DESCRIPTOR {} of {}", was.kind as char, name(*pipeline)), || format!("at {place:x}: {} became {}", w.descriptor(*was), w.descriptor(is)));
        }
    }
    for (address, start, length, (pipeline, why)) in &f.blocks {
        let was = &f.bytes[*start..*start + *length];
        let Some(is) = w.bytes(*address, *length as u32).filter(|is| *is != was) else { continue };
        let first = was.iter().zip(is).position(|(a, b)| a != b).unwrap_or(0) & !3;
        let words = |b: &[u8]| b[first..].chunks_exact(4).take(6).map(|w| format!("{:.4}", f32::from_le_bytes(w.try_into().unwrap()))).collect::<Vec<_>>().join(" ");
        let differ = was.iter().zip(is).filter(|(a, b)| a != b).count();
        found(format!("MEMORY {why} {}", name(*pipeline)), || {
            format!("{address:x}+{length}, {differ} bytes, from {first} on: {} became {} ({})", words(was), words(is), w.buffer(*address).map(|(b, at)| format!("{}+{at}", w.describe(b.pointer))).unwrap_or_default())
        });
    }
}

fn work() {
    loop {
        let flight = {
            let mut flights = lock(&FLIGHTS);
            loop {
                match flights.pop_front() {
                    Some(f) => break f,
                    None => flights = NEWS.wait(flights).unwrap_or_else(|e| e.into_inner()),
                }
            }
        };
        std::thread::sleep(flight.due.saturating_duration_since(Instant::now()));
        compare(&flight);
        {
            let mut flying = lock(&FLYING);
            for p in &flight.pipelines {
                if let Some(n) = flying.get_mut(p) {
                    *n -= 1;
                    if *n == 0 {
                        flying.remove(p);
                    }
                }
            }
        }
        if let Some((fence, _)) = lock(&FENCE).as_ref() {
            // SAFETY: plain call.
            let _ = unsafe { fence.Signal(flight.number) };
        }
    }
}

unsafe extern "system" fn release_pipeline(this: usize) -> u32 {
    // SAFETY: the method that this stands in for.
    let left = unsafe { transmute::<usize, unsafe extern "system" fn(usize) -> u32>(RELEASE_PIPELINE.load(Relaxed))(this) };
    if left == 0 && on() {
        let held = lock(&FLYING).contains_key(&this);
        let open = lock(&OPEN).values().any(|r| r.pipelines.contains(&this));
        if held || open {
            let who = callers();
            let name = world().pipelines.get(&this).map(|p| p.name.clone()).unwrap_or_default();
            found(format!("PIPELINE let go while {}, by {who}", if held { "in use" } else { "its list is open" }), || name);
        }
    }
    left
}

/// A pipeline was made: from now on its end is noticed.
pub fn made(pipeline: usize) {
    if RELEASE_PIPELINE.load(Relaxed) == 0 {
        // SAFETY: a live object; all pipelines have the same table.
        unsafe {
            let table = (pipeline as *const *const usize).read();
            RELEASE_PIPELINE.store(table.add(2).read(), Relaxed);
            hook::method(pipeline as *const c_void, 2, release_pipeline as *const () as usize);
        }
    }
}

/// A buffer is gone, its memory can't be read anymore.
pub fn gone(thing: usize) {
    if on() {
        world().buffers.retain(|_, b| b.pointer != thing);
    }
}

/// `MS` to begin or end, nothing for a report.
pub fn order(lag: Option<u32>) -> Result<String, String> {
    let Some(lag) = lag else { return Ok(report()) };
    if ORIGINALS[0].load(Relaxed) == 0 {
        return Err("start the game with --env ELDEN_CAPTURE=1 --env ELDEN_EARLY=1".into());
    }
    if lag > 0 && lock(&FENCE).is_none() {
        let queue = crate::gpu::queue().ok_or("no queue")?;
        // SAFETY: plain calls.
        let fence = unsafe {
            let mut device = None::<ID3D12Device>;
            queue.GetDevice(&mut device).map_err(|e| e.to_string())?;
            device.ok_or("no device")?.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(|e| e.to_string())?
        };
        *lock(&FENCE) = Some((fence, 0));
        std::thread::spawn(work);
    }
    LAG.store(lag, Relaxed);
    if lag == 0 {
        lock(&OPEN).clear();
    }
    Ok(format!("every submission is held back for {lag} ms"))
}

fn report() -> String {
    let [submissions, places, blocks, bytes] = LOOKED.each_ref().map(|l| l.swap(0, Relaxed));
    let mut out = format!("{submissions} submissions, {places} descriptors, {blocks} blocks of memory with {} MB looked at, indices of the processor reach over up to {} corners", bytes >> 20, LONGEST.swap(0, Relaxed));
    for (kind, (count, example)) in std::mem::take(&mut *lock(&FOUND)) {
        let _ = write!(out, "\n  {count} x {kind}: {example}");
    }
    out
}
