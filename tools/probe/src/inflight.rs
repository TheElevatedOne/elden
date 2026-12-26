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
use crate::early;

/// How long a submission is held back, in ms. 0: nothing is looked at.
static LAG: AtomicU32 = AtomicU32::new(0);
static OPEN: LazyLock<Mutex<HashMap<usize, Recording>>> = LazyLock::new(Default::default);
static CONTENTS: LazyLock<bool> = LazyLock::new(|| std::env::var_os("ELDEN_BLANK").is_some());
static FLIGHTS: Mutex<VecDeque<Flight>> = Mutex::new(VecDeque::new());
static NEWS: Condvar = Condvar::new();
static FENCE: Mutex<Option<(ID3D12Fence, u64)>> = Mutex::new(None);
/// Pipelines of submissions that are held back: how many of those use it.
static FLYING: LazyLock<Mutex<HashMap<usize, u32>>> = LazyLock::new(Default::default);
static FOUND: LazyLock<Mutex<BTreeMap<String, (u32, String)>>> = LazyLock::new(Default::default);
/// Submissions, descriptors, blocks of memory, and bytes that were looked at.
static LOOKED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// Of rays: tables, records in them, trees in scenes, and textures and buffers in all that were held on to.
static LOOKED_RAYS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// Textures and buffers that submissions need which are held back: how many of those, and what for.
static THINGS: LazyLock<Mutex<HashMap<usize, (u32, String)>>> = LazyLock::new(Default::default);
/// Those that are gone, and by whom.
static DEAD: LazyLock<Mutex<HashMap<usize, String>>> = LazyLock::new(Default::default);
/// Counts the textures and buffers that are deleted, and says for each place of memory which number its last one had.
static CLOCK: AtomicU64 = AtomicU64::new(0);
static DIED: LazyLock<Mutex<HashMap<usize, (u64, Instant, String)>>> = LazyLock::new(Default::default);
static LOOKED_STALE: AtomicU64 = AtomicU64::new(0);

pub fn clock() -> u64 {
    CLOCK.load(Relaxed)
}

/// A descriptor of something that was deleted after it was written: what that was, and how long ago it went.
fn stale(d: &Descriptor) -> Option<String> {
    if d.kind == b'b' {
        // Constants: the buffer that was at their address.
        LOOKED_STALE.fetch_add(1, Relaxed);
        let graves = lock(&GRAVES);
        let (start, (size, when, what, number)) = graves.range(..=d.what).next_back()?;
        return (d.what < start + size && *number > d.written).then(|| format!("{what}, deleted {} ms ago", when.elapsed().as_millis()));
    }
    if !matches!(d.kind, b't' | b'u') || d.what == 0 {
        return None;
    }
    LOOKED_STALE.fetch_add(1, Relaxed);
    let died = lock(&DIED);
    let (number, when, what) = died.get(&(d.what as usize))?;
    (*number > d.written).then(|| format!("{what}, deleted {} ms ago", when.elapsed().as_millis()))
}

/// Where buffers were that are gone: how large, when, and by whom.
static GRAVES: LazyLock<Mutex<BTreeMap<u64, (u64, Instant, String, u64)>>> = LazyLock::new(Default::default);
/// How many textures and buffers had been deleted when the tree at an address was built or fitted last.
static BUILT: LazyLock<Mutex<HashMap<u64, u64>>> = LazyLock::new(Default::default);
/// Trees of scenes that were asked for their age, and those that nobody was seen building.
static LOOKED_BUILT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// The trees in each scene, by the address of the scene.
static SCENES: LazyLock<Mutex<HashMap<u64, Vec<u64>>>> = LazyLock::new(Default::default);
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
    /// Scenes that are built: where to, where its things are described, and how many.
    scenes: Vec<(u64, u64, u32)>,
    rays: Vec<Rays>,
    /// What shaders of the mods read, which their registers don't tell.
    needs: Vec<usize>,
    trees: Vec<Tree>,
    /// Buffers that something is copied into.
    fills: Vec<usize>,
    /// Which register of a shader a place in the heap belongs to.
    registers: HashMap<u64, u32>,
    /// Other addresses that the card reads or writes, what for, and when that was recorded by whom.
    places: HashMap<(u64, &'static str), (Instant, String)>,
}

/// A tree for rays that is built or fitted, and what the card reads and writes for it.
pub struct Tree {
    pub again: bool,
    /// Where, how many bytes, what for.
    pub ranges: Vec<(u64, u64, &'static str)>,
    pub parts: Vec<Part>,
    pub by: String,
    /// Of each part what may not change when a tree is fitted: indices, corners, flags, the two formats, whether it has indices and a place.
    pub shape: Vec<[u32; 7]>,
    /// The tree that this one is fitted from.
    pub from: u64,
}

/// The shape that the tree at an address was built or fitted with last.
static SHAPES: LazyLock<Mutex<HashMap<u64, Vec<[u32; 7]>>>> = LazyLock::new(Default::default);
/// Fits compared with what they come from, fits of unknown trees, parts without corners, and those of them with indices.
static LOOKED_SHAPES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// A fit may move corners, and nothing else: Direct3D says that the rest has to be as it was when the tree was built.
fn shaped(to: u64, tree: &Tree) {
    let mut shapes = lock(&SHAPES);
    let mut differs = None;
    if tree.again {
        match shapes.get(&if tree.from != 0 { tree.from } else { to }) {
            Some(built) => {
                LOOKED_SHAPES[0].fetch_add(1, Relaxed);
                if *built != tree.shape {
                    let k = built.iter().zip(&tree.shape).position(|(a, b)| a != b);
                    let (was, is) = (k.map(|k| built[k]), k.map(|k| tree.shape[k]));
                    differs = Some(format!("{} parts then, {} now; part {k:?} then {was:?}, now {is:?}; {}", built.len(), tree.shape.len(), tree.by));
                }
            }
            None => _ = LOOKED_SHAPES[1].fetch_add(1, Relaxed),
        }
    }
    for part in tree.shape.iter().filter(|p| p[1] == 0 && p[6] != 2) {
        LOOKED_SHAPES[2].fetch_add(1, Relaxed);
        LOOKED_SHAPES[3].fetch_add(u64::from(part[0] != 0), Relaxed);
    }
    shapes.insert(to, tree.shape.clone());
    drop(shapes);
    if let Some(differs) = differs {
        found("TREE fitted with other triangles than it was built with".into(), || differs);
    }
}

pub struct Part {
    pub indices: u64,
    pub count: u32,
    pub wide: bool,
    pub corners: u64,
    pub step: u64,
    pub corner_count: u32,
    pub format: i32,
}

/// Which buffers were filled by copies, whether that list was handed over, and when.
static FILLS: LazyLock<Mutex<HashMap<usize, (bool, Instant)>>> = LazyLock::new(Default::default);
/// Trees whose corners and indices are looked at once the copies into them must be done.
static LATER: Mutex<VecDeque<(Instant, Tree)>> = Mutex::new(VecDeque::new());
static LOOKED_TREES: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

pub fn tree(list: usize, tree: impl FnOnce() -> Tree) {
    if on() {
        let tree = tree();
        if let Some((to, ..)) = tree.ranges.first() {
            lock(&BUILT).insert(*to, clock());
            shaped(*to, &tree);
        }
        with(list, |r| r.trees.push(tree));
    }
}

pub fn fill(list: usize, buffer: usize) {
    if on() {
        lock(&FILLS).insert(buffer, (false, Instant::now()));
        with(list, |r| r.fills.push(buffer));
    }
}

/// Before a list with it is handed over: everything must fit into its buffer, and be there already.
fn check_tree(t: &Tree) {
    LOOKED_TREES[usize::from(t.again)].fetch_add(1, Relaxed);
    let mut ranges = t.ranges.clone();
    for p in &t.parts {
        ranges.push((p.indices, u64::from(p.count) * if p.wide { 4 } else { 2 }, "indices"));
        ranges.push((p.corners, p.step * u64::from(p.corner_count.max(1) - 1) + if p.format == 6 { 12 } else { 8 }, "corners"));
    }
    let kind = if t.again { "fitted" } else { "built" };
    let owners = early::buffers(&ranges.iter().map(|r| r.0).collect::<Vec<_>>());
    for ((from, size, what), owner) in ranges.into_iter().zip(owners) {
        let Some((owner, (start, length))) = owner.and_then(|o| Some((o, early::extent(o)?))) else { continue };
        if size > 0 && from + size > start + length {
            found(format!("TREE {kind}: {what} go past the end of their buffer"), || {
                format!("{from:x} + {size:x}, buffer {start:x} + {length:x}, {} parts, by {}", t.parts.len(), t.by)
            });
        }
        if !t.again && what == "indices" && size > 0 {
            match lock(&FILLS).get(&owner) {
                Some((false, when)) => found("TREE built: its indices are copied only in a later list".into(), || {
                    format!("recorded {} ms ago, by {}", when.elapsed().as_millis(), t.by)
                }),
                Some(_) => {}
                None => found("TREE built: nothing was copied into its indices".into(), || format!("{}, by {}", early::describe(owner).unwrap_or_default(), t.by)),
            }
        }
    }
}

/// With the processor as graphics card, addresses for the card are its own.
fn check_contents(t: &Tree) {
    let ends = |place: u64| early::buffers(&[place])[0].and_then(early::extent).map(|(start, size)| start + size);
    for (k, p) in t.parts.iter().enumerate() {
        let (Some(end), Some(corners_end)) = (ends(p.indices), ends(p.corners)) else { continue };
        let width = if p.wide { 4 } else { 2 };
        if p.count == 0 || p.indices + u64::from(p.count) * width > end {
            continue;
        }
        // SAFETY: inside of a buffer that is there; the engine deletes nothing for some frames after giving it up.
        let most = unsafe {
            if p.wide {
                std::slice::from_raw_parts(p.indices as *const u32, p.count as usize).iter().copied().max()
            } else {
                std::slice::from_raw_parts(p.indices as *const u16, p.count as usize).iter().map(|i| u32::from(*i)).max()
            }
        }
        .unwrap_or(0);
        LOOKED_TREES[2].fetch_add(1, Relaxed);
        let tell = || format!("part {k} of {}, corner {most} of {}, {} indices, step {}, by {}", t.parts.len(), p.corner_count, p.count, p.step, t.by);
        if p.corners + u64::from(most) * p.step + 8 > corners_end {
            found("TREE: an index leads past the end of the buffer with the corners".into(), tell);
        } else if most >= p.corner_count {
            found("TREE: an index leads past the corners it may use".into(), tell);
        }
    }
}

/// Rays go through a table with records for all surfaces, and through the scene whose view is at the last address.
struct Rays {
    table: u64,
    stride: u64,
    count: u32,
    scene: u64,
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
    things: Vec<usize>,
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

/// Memory of the card that a list needs.
pub fn place(list: usize, address: u64, what: &'static str, more: impl FnOnce() -> String) {
    if address != 0 && on() {
        let more = more();
        with(list, |r| _ = r.places.entry((address, what)).or_insert_with(|| (Instant::now(), more)));
    }
}

pub fn scene(list: usize, to: u64, things: u64, count: u32) {
    lock(&BUILT).insert(to, clock());
    with(list, |r| r.scenes.push((to, things, count)));
}

/// For the mods, and for the game's own rays.
#[unsafe(no_mangle)]
pub extern "system" fn elden_rays(list: usize, table: u64, stride: u64, count: u32, scene: u64) {
    with(list, |r| {
        // The game has it at the start of its second table.
        let scene = r.arguments[1].get(&1).copied().unwrap_or(scene);
        r.rays.push(Rays { table, stride, count, scene });
    });
}

/// A shader of a mod in this list reads or writes this.
pub fn needs(list: usize, thing: usize) {
    with(list, |r| r.needs.push(thing));
}

/// What the records of a table name: buffers with corners, textures with holes and colours. And the trees of the scene.
#[allow(clippy::too_many_arguments)]
fn behind(
    w: &World,
    visible: &[(u64, u64, &[Descriptor])],
    rays: &Rays,
    things: &mut Vec<(usize, String)>,
    trees: &mut Vec<u64>,
    read: &mut Vec<(u64, Descriptor, usize)>,
    constants: &mut Vec<(u64, u32)>,
) {
    let step = INCREMENTS[0].load(Relaxed) as u64;
    LOOKED_RAYS[0].fetch_add(1, Relaxed);
    // Shorter records have no tables. That is all there is while the world is loaded.
    for k in (0..u64::from(rays.count)).filter(|_| rays.stride >= 64) {
        let Some(record) = w.bytes(rays.table + k * rays.stride, 64).filter(|b| b.len() == 64) else {
            found("RAYS: a table can't be read".into(), || format!("{:x}", rays.table));
            break;
        };
        let word = |i: usize| u64::from_le_bytes(record[i * 8..i * 8 + 8].try_into().unwrap());
        let bits = word(7) as u32;
        if bits == 0 {
            continue;
        }
        LOOKED_RAYS[1].fetch_add(1, Relaxed);
        let (color, holes) = (bits >> 11 & 31, bits >> 2 & 31);
        // What `things.cs.hlsl` reads of the constants: of the model, the rows of the tiling, and the rows of the material.
        let (tree, known) = (bits >> 26 & 1 == 1, bits >> 30 & 1 == 0);
        let rows = if tree { 0 } else if known { (bits >> 16 & 15).max(bits >> 7 & 15) + 1 } else { 1 };
        let tint = if known { (bits >> 20 & 63).max(1) + 1 } else { 2 };
        for (n, what, needs) in [(0, "constants of the model", 28), (1, "constants of the tiling", rows * 16), (3, "constants of the material", tint * 16)] {
            let place = word(4) + n * step;
            match at(visible, place) {
                Some(d) if d.kind == b'b' => {
                    read.push((place, d, 0));
                    constants.push((d.what, needs.min(d.size)));
                    if d.size < needs {
                        found(format!("RAYS {what}: shorter than what is read"), || format!("{} bytes, {needs} read, record {k}, bits {bits:x}", d.size));
                    }
                    if let Some(was) = stale(&d) {
                        found(format!("RAYS {what}: STALE descriptor"), || format!("record {k} of {}, bits {bits:x}, made for {was}", rays.count));
                    } else if w.buffer(d.what).is_none() && early::buffers(&[d.what])[0].is_none() {
                        found(format!("RAYS {what}: in no buffer"), || format!("record {k} of {}, bits {bits:x}, {:x}", rays.count, d.what));
                    }
                }
                d => found(format!("RAYS {what}: nothing there but '{}'", d.map_or('-', |d| if d.kind == 0 { '0' } else { d.kind as char })), || {
                    format!("record {k} of {}, bits {bits:x}", rays.count)
                }),
            }
        }
        let mut places = vec![(word(5), "indices"), (word(5) + step, "corners")];
        if bits & 1 == 1 {
            places.extend([(word(5) + 2 * step, "corners 1, not read"), (word(5) + 3 * step, "coordinates in 2")]);
        } else {
            places.push((word(5) + 2 * step, "coordinates in 1"));
        }
        // The first texture is taken for a material that isn't known.
        let unknown = bits >> 30 & 1 == 1;
        if color != 31 || unknown {
            places.push((word(6) + if unknown { 0 } else { u64::from(color) } * step, "colour"));
        }
        if holes != 31 && bits >> 27 & 1 == 1 {
            places.push((word(6) + if unknown { 0 } else { u64::from(holes) } * step, "holes"));
        }
        for (place, what) in places {
            read.extend(at(visible, place).map(|d| (place, d, 0)));
            if let Some(d) = at(visible, place)
                && let Some(was) = stale(&d)
            {
                found(format!("RAYS {what}: STALE descriptor"), || {
                    let now = early::describe(d.what as usize).unwrap_or("nothing".into());
                    format!("record {k} of {}, bits {bits:x}, made for {was}; there now: {now}", rays.count)
                });
            }
            match at(visible, place) {
                Some(d) if d.kind == b't' && d.what != 0 => things.push((d.what as usize, format!("RAYS {what}, record {k} of {}, bits {bits:x}", rays.count))),
                Some(d) => found(format!("RAYS {what}: no texture or buffer there but '{}'", d.kind as char), || format!("record {k}, bits {bits:x}")),
                None => found(format!("RAYS {what}: an address outside of the heap"), || format!("record {k}, bits {bits:x}, {place:x}")),
            }
        }
    }
    // The game's cubes of the surroundings, behind the scene. The own rays read the second one.
    for (k, what) in [(1, "first cube"), (2, "second cube")] {
        match at(visible, rays.scene + k * step) {
            Some(d) if d.kind == b't' && d.what != 0 => {
                if let Some(was) = stale(&d) {
                    found(format!("RAYS {what}: STALE descriptor"), || format!("made for {was}"));
                }
                read.push((rays.scene + k * step, d, 0));
                things.push((d.what as usize, format!("RAYS {what}")));
            }
            d => found(format!("RAYS {what}: nothing there but '{}'", d.map_or('-', |d| d.kind as char)), String::new),
        }
    }
    match at(visible, rays.scene) {
        Some(d) if d.kind == b'a' => {
            trees.push(d.what);
            match lock(&SCENES).get(&d.what) {
                Some(all) => trees.extend(all),
                // The empty one from the start of the game, for example.
                None => found("RAYS: a scene that was built before this began".into(), || format!("{:x} with {:?} things", d.what, early::things_in(d.what))),
            }
        }
        d => found("RAYS: no scene".into(), || format!("{:?} at {:x}", d.map(|d| d.kind as char), rays.scene)),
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
                    if let Use::Place(place) = used {
                        r.registers.insert(place, *register);
                    }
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
    let mut flight =
        Flight { due: Instant::now(), number: 0, places: Vec::new(), blocks: Vec::new(), bytes: Vec::new(), pipelines: Vec::new(), things: Vec::new() };
    let (mut things, mut trees) = (Vec::<(usize, String)>::new(), Vec::new());
    {
        let w = world();
        let visible = w.visible();
        let mut done = HashSet::new();
        for (to, from, count) in recordings.iter().flat_map(|r| &r.scenes) {
            // Each thing in it takes 64 bytes, and its tree is the last of them.
            let all = w.bytes(*from, count * 64).unwrap_or_default();
            if all.len() < *count as usize * 64 {
                found("SCENE: its things can't be read".into(), || format!("{count} at {from:x}"));
            }
            let trees = all.chunks_exact(64).map(|b| u64::from_le_bytes(b[56..].try_into().unwrap())).filter(|t| *t != 0).collect();
            lock(&SCENES).insert(*to, trees);
        }
        for r in &recordings {
            let mut constants = Vec::new();
            r.rays.iter().for_each(|rays| behind(&w, &visible, rays, &mut things, &mut trees, &mut flight.places, &mut constants));
            // The processor may not write there either until the card is done.
            let scenes = r.scenes.iter().map(|(_, from, count)| (*from, u64::from(*count) * 64, "things of a scene"));
            let tables = r.rays.iter().map(|t| (t.table, t.stride * u64::from(t.count), "table for rays"));
            let constants = constants.into_iter().map(|(from, size)| (from, u64::from(size), "constants of a surface for rays"));
            for (from, size, what) in scenes.chain(tables).chain(constants) {
                if done.insert((from, size as u32))
                    && let Some(bytes) = w.bytes(from, size as u32)
                {
                    flight.blocks.push((from, flight.bytes.len(), bytes.len(), (0, what)));
                    flight.bytes.extend_from_slice(bytes);
                }
            }
            things.extend(r.needs.iter().map(|t| (*t, "own shader".to_owned())));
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
                        if let Some(was) = stale(&d) {
                            let name = w.pipelines.get(&why.0).map(|p| p.name.rsplit('\\').next().unwrap_or_default().to_owned()).unwrap_or_default();
                            let register = r.registers.get(&place).copied().unwrap_or(u32::MAX);
                            found(format!("STALE descriptor {}{register} of {name}", d.kind as char), || {
                                format!("made for {was}; there now: {}", early::describe(d.what as usize).unwrap_or("nothing".into()))
                            });
                        }
                        flight.places.push((place, d, why.0));
                        if matches!(d.kind, b't' | b'u') && d.what != 0 {
                            let name = w.pipelines.get(&why.0).map(|p| p.name.rsplit('\\').next().unwrap_or_default());
                            things.push((d.what as usize, format!("descriptor {}{} of {}", d.kind as char, r.registers.get(&place).copied().unwrap_or(u32::MAX), name.unwrap_or_default())));
                        }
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
    let mut recordings = recordings;
    for r in &mut recordings {
        let mut fills = lock(&FILLS);
        for buffer in &r.fills {
            if let Some(f) = fills.get_mut(buffer) {
                f.0 = true;
            }
        }
        drop(fills);
        for tree in r.trees.drain(..) {
            check_tree(&tree);
            if !tree.again && *CONTENTS {
                lock(&LATER).push_back((Instant::now() + Duration::from_millis(150), tree));
            }
        }
    }
    let places: Vec<_> = recordings.iter().flat_map(|r| r.places.iter()).collect();
    let owners = early::buffers(&places.iter().map(|p| p.0.0).collect::<Vec<_>>());
    for (((place, what), (recorded, by)), thing) in places.iter().zip(owners) {
        match thing {
            Some(thing) => things.push((thing, what.to_string())),
            None => found(format!("{what}: in no buffer"), || {
                let graves = lock(&GRAVES);
                let grave = graves.range(..=*place).next_back().filter(|(start, g)| *place < *start + g.0);
                let grave = grave.map_or("never seen".into(), |(_, g)| format!("deleted {} ms ago: {}", g.1.elapsed().as_millis(), g.2));
                format!("{place:x}, recorded {} ms ago: {by}; {grave}; {}", recorded.elapsed().as_millis(), early::around(*place))
            }),
        }
    }
    LOOKED_RAYS[2].fetch_add(trees.len() as u64, Relaxed);
    // A tree whose buffer went after it was built is gone, whatever has its address now.
    let old: Vec<(u64, String)> = {
        let (built, graves) = (lock(&BUILT), lock(&GRAVES));
        let old = |place: &u64| {
            LOOKED_BUILT[0].fetch_add(1, Relaxed);
            let Some(stamp) = built.get(place) else {
                LOOKED_BUILT[1].fetch_add(1, Relaxed);
                return None;
            };
            let (start, (size, when, what, number)) = graves.range(..=*place).next_back()?;
            (*place < start + size && number > stamp).then(|| (*place, format!("{what}, deleted {} ms ago", when.elapsed().as_millis())))
        };
        trees.iter().filter_map(old).collect()
    };
    for (place, was) in old {
        found("RAYS: a tree whose memory was deleted after it was built".into(), || format!("{place:x}: {was}"));
    }
    for (place, thing) in trees.iter().zip(early::buffers(&trees)) {
        match thing {
            Some(thing) => things.push((thing, "RAYS tree".into())),
            None => found("RAYS: a tree in no buffer".into(), || format!("{place:x}")),
        }
    }
    things.sort_by_key(|t| t.0);
    things.dedup_by_key(|t| t.0);
    LOOKED_RAYS[3].fetch_add(things.len() as u64, Relaxed);
    {
        let dead = lock(&DEAD);
        let mut all = lock(&THINGS);
        for (thing, how) in things {
            if let Some((since, what, used)) = lock(&ORPHANS).get_mut(&thing) {
                *used += 1;
                found("USED after its heap was let go".into(), || format!("{what}, {} ms after that: {how}", since.elapsed().as_millis()));
            }
            if let Some(who) = dead.get(&thing) {
                let kind = how.split(", record").next().unwrap_or_default();
                found(format!("GONE BEFORE it is handed over: {kind}"), || format!("{how}: {thing:x} {who}"));
                continue;
            }
            flight.things.push(thing);
            all.entry(thing).or_insert((0, how)).0 += 1;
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

/// The same for others who look.
pub fn tell(kind: String, example: impl FnOnce() -> String) {
    found(kind, example);
}

/// The trees of all things in a scene, with the masks that say which rays can meet them.
pub fn instances(address: u64, count: u32) -> Option<Vec<(u64, u8)>> {
    let w = world();
    // 64 bytes each: where it is, its number with the mask, its first record, and its tree.
    let all = w.bytes(address, count * 64).unwrap_or_default();
    (all.len() == count as usize * 64)
        .then(|| all.chunks_exact(64).map(|b| (u64::from_le_bytes(b[56..].try_into().unwrap()), b[51])).collect())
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
        None if p == 0 => "the rays".into(),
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
        while let Some((_, tree)) = {
            let mut later = lock(&LATER);
            later.front().is_some_and(|(when, _)| *when < Instant::now()).then(|| later.pop_front()).flatten()
        } {
            check_contents(&tree);
        }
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
        {
            let mut all = lock(&THINGS);
            for thing in &flight.things {
                if let Some(entry) = all.get_mut(thing) {
                    entry.0 -= 1;
                    if entry.0 == 0 {
                        all.remove(thing);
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
    // From the start on, so that old descriptors are known as such later.
    if ORIGINALS[0].load(Relaxed) != 0
        && let Some(what) = early::describe(thing)
    {
        let by = callers().split(' ').filter(|c| c.starts_with("eldenring")).take(4).collect::<Vec<_>>().join(" ");
        let number = CLOCK.fetch_add(1, Relaxed) + 1;
        if let Some((start, size)) = early::extent(thing) {
            lock(&GRAVES).insert(start, (size, Instant::now(), format!("{what}, by {by}"), number));
        }
        lock(&DIED).insert(thing, (number, Instant::now(), format!("{what}, by {by}")));
    }
    if on() {
        lock(&FILLS).remove(&thing);
    }
    if on() {
        world().buffers.retain(|_, b| b.pointer != thing);
        let needed = lock(&THINGS).get(&thing).map(|(n, how)| (*n, how.clone()));
        let what = early::describe(thing).unwrap_or_default();
        if let Some((since, what, used)) = lock(&ORPHANS).remove(&thing) {
            log!("inflight: {what} lived {} ms longer than its heap, used by {used} submissions meanwhile, let go by {}", since.elapsed().as_millis(), callers());
        }
        if let Some((n, how)) = needed {
            let kind = how.split(", record").next().unwrap_or_default();
            found(format!("LET GO while the card needs it: {kind}"), || format!("{how}: {what}, {n} submissions, by {}", callers()));
        }
        // Nobody holds the pictures of the window between two frames, and still they are there.
        if !what.is_empty() {
            lock(&DEAD).insert(thing, format!("{what}, by {}", callers()));
        }
    }
}

/// Things whose heap is gone: when, what they are, and by whom.
static ORPHANS: LazyLock<Mutex<HashMap<usize, (Instant, String, u32)>>> = LazyLock::new(Default::default);

/// The engine has given back a whole heap, with these things still in it.
pub fn heap_gone(things: Vec<usize>) {
    if !on() || things.is_empty() {
        return;
    }
    let by = callers();
    for (thing, what) in early::living(&things) {
        let needed = lock(&THINGS).get(&thing).map(|(n, how)| (*n, how.clone()));
        match needed {
            Some((n, how)) => found("HEAP LET GO while the card needs something in it".into(), || format!("{what}, {n} submissions, {how}, by {by}")),
            None => {
                log!("inflight: a heap is gone, but {what} in it still lives; {} holds on it, by {by}", early::holds(thing));
                lock(&ORPHANS).insert(thing, (Instant::now(), what.clone(), 0));
                found("HEAP let go with something in it that still lives".into(), || format!("{what}, by {by}"));
            }
        }
    }
}

/// Somebody lets go of something. It must still be there.
pub fn again(thing: usize) {
    static LOOKED_AT: AtomicU64 = AtomicU64::new(0);
    if !on() {
        return;
    }
    LOOKED_AT.fetch_add(1, Relaxed);
    let who = lock(&DEAD).get(&thing).cloned();
    if let Some(who) = who {
        let by = callers();
        log!("inflight: LET GO ONCE MORE: {who}, now by {by}");
        found("LET GO ONCE MORE than it was held".into(), || format!("{who}, now by {by}"));
    }
}

/// Something new may be in the place of something that is gone.
pub fn born(thing: usize) {
    if on() {
        lock(&DEAD).remove(&thing);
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
    let [tables, records, trees, things] = LOOKED_RAYS.each_ref().map(|l| l.swap(0, Relaxed));
    let _ = write!(out, "; rays: {tables} tables, {records} records, {trees} trees; {things} things held");
    let _ = write!(out, "; {} descriptors asked for their age, {} deaths", LOOKED_STALE.load(Relaxed), clock());
    let [built, fitted, parts] = LOOKED_TREES.each_ref().map(|l| l.load(Relaxed));
    let _ = write!(out, "; {built} trees built, {fitted} fitted, indices of {parts} parts");
    let [asked, unknown] = LOOKED_BUILT.each_ref().map(|l| l.swap(0, Relaxed));
    let _ = write!(out, "; {asked} trees of scenes asked for their age, {unknown} never seen built");
    let [fits, strangers, empty, indexed] = LOOKED_SHAPES.each_ref().map(|l| l.swap(0, Relaxed));
    let _ = write!(out, "; {fits} fits compared with their trees, {strangers} of unknown ones; {empty} parts without corners, {indexed} of them with indices");
    for (kind, (count, example)) in std::mem::take(&mut *lock(&FOUND)) {
        let _ = write!(out, "\n  {count} x {kind}: {example}");
    }
    out
}
