//! Looks whether something is let go while the graphics card can still be using it: what the engine throws away, and the memory
//! of command lists. Only looks, changes nothing.
use std::{
    cell::Cell,
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    ffi::c_void,
    mem::transmute,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
};

use elden_common::{
    hook::{self, Registers},
    log, module, rtti,
};
use crate::{capture::inflight, comings, states::States};
use windows::{
    Win32::{
        Graphics::{Direct3D12::*, Dxgi::Common::DXGI_FORMAT_R32_UINT},
        System::Diagnostics::Debug::RtlCaptureStackBackTrace,
    },
    core::Interface,
};

/// The engine puts a thing on the pile of thrown away ones, and goes through the pile once per frame, deleting what is due.
const THROW: usize = 0x1af6440;
const TICK: usize = 0x1af5c70;
const DELETE: usize = 0x1af5d1c;
/// Where a descriptor of constants is copied for a draw: `mov r9, [rbp + 0x48]`, with the constants in rbp.
const CONSTANTS: usize = 0x1e9d5f8;
/// The mods let the engine keep things this many frames longer than it would by itself.
const LONGER: u64 = 6;

static EXECUTE: AtomicUsize = AtomicUsize::new(0);
static RESET_LIST: AtomicUsize = AtomicUsize::new(0);
static RESET_MEMORY: AtomicUsize = AtomicUsize::new(0);
static RELEASE_MEMORY: AtomicUsize = AtomicUsize::new(0);
static THROW_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static TICK_ORIGINAL: AtomicUsize = AtomicUsize::new(0);

struct Queue {
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    given: u64,
}

const TICKS: usize = 256;

#[derive(Default)]
struct Counts {
    ticks: u32,
    /// How many frames weren't finished at the end of a frame, that one included.
    unfinished: [u32; 10],
    deleted: u32,
    /// Thrown away in a frame that wasn't finished when the engine by itself would have deleted it; the same if the frame after
    /// it still used the thing; and both again for the real moment.
    alone: [u32; 2],
    real: [u32; 2],
    resets: u32,
    early_resets: u32,
}

struct State {
    queues: HashMap<usize, Queue>,
    main: usize,
    /// Which memory a list writes to, and the last submission with a list of that memory.
    lists: HashMap<usize, usize>,
    used: HashMap<usize, (usize, u64)>,
    tick: u64,
    ends: [u64; TICKS],
    done: [u64; TICKS],
    /// The frames in which a thing was put on the pile. A counted one can be there more than once.
    thrown: HashMap<usize, VecDeque<u64>>,
    classes: HashMap<String, [u32; 3]>,
    /// Every recording of a list has a number. Where it was submitted, and which one a list is at.
    recordings: u64,
    /// Submissions with lower numbers were forgotten.
    forgotten: u64,
    recording: HashMap<usize, u64>,
    submitted: HashMap<u64, (usize, u64)>,
    /// Textures and buffers: what they are, and the last recording that used them, with how.
    things: HashMap<usize, (String, u64, u64)>,
    places: BTreeMap<u64, usize>,
    uses: HashMap<usize, (usize, u64, &'static str)>,
    gone: [u32; 4],
    /// For large shadow maps: the frame of the last use, and who it was.
    large: HashMap<usize, (u64, String)>,
    counts: Counts,
    told: u32,
    /// The last copy of each thing: the frame and who asked for it.
    copies: HashMap<usize, (u64, String)>,
    /// Recordings that weren't handed over when something of theirs went: the frame of that.
    late: HashMap<u64, u64>,
    /// When a recording got its first copy, and how long it took from there until it was handed over: up to 2, 5, 10, 20 ms and so on.
    first: HashMap<u64, std::time::Instant>,
    ages: [u32; 12],
    oldest: f32,
    /// Who lets things go for good: how often, and how much memory.
    letters: BTreeMap<String, (u32, u64)>,
    states: States,
    bytes: HashMap<usize, u64>,
    /// What was deleted: its class, by what, when, and how long it had been on the pile.
    graves: HashMap<usize, (String, u64, u64)>,
    nameless: u32,
    trees: HashMap<usize, Vec<Tree>>,
    /// Since when a list is open, in frames too, by whom, and whether trees are built in it.
    opened: HashMap<usize, (std::time::Instant, u64, String, bool)>,
    /// Lists that were open for long: how many, the longest time and the most frames, and the last one who handed it over.
    old: BTreeMap<String, (u32, f32, u64, String)>,
    built: std::collections::BTreeSet<u64>,
    scenes: HashMap<u64, usize>,
}
// SAFETY: Direct3D 12 objects can be used from any thread.
unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static ORDER: Mutex<()> = Mutex::new(());

thread_local! {
    static INSIDE: Cell<bool> = const { Cell::new(false) };
}

fn with<R>(work: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(work)
}

impl State {
    fn finished(&self, queue: usize) -> u64 {
        // SAFETY: plain call.
        self.queues.get(&queue).map_or(u64::MAX, |q| unsafe { q.fence.GetCompletedValue() })
    }
}

/// For the mods: a shader in this list is about to use a thing in this way.
#[unsafe(no_mangle)]
pub extern "system" fn elden_needs(list: usize, thing: usize, state: i32) {
    inflight::needs(list, thing);
    with(|s| {
        s.use_thing(list, thing, "shader");
        s.states.needs(list, thing, u32::MAX, state, short);
    });
}

/// Who builds trees, and who fits them anew: how often.
static BUILDERS: Mutex<BTreeMap<(bool, String), u32>> = Mutex::new(BTreeMap::new());

/// A part of a tree in words, and who builds it.
fn triangles(t: &D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC, k: usize, again: bool) -> String {
    format!(
        "part {k}, again {again}, {} indices f{} at {:x}, {} corners at {:x}, by {}",
        t.IndexCount, t.IndexFormat.0, t.IndexBuffer, t.VertexCount, t.VertexBuffer.StartAddress, callers()
    )
}

/// What is built for rays, in the order in which it reaches Direct3D.
#[derive(Clone, Copy)]
enum Tree {
    /// Where to, and from what, if it is only fitted anew.
    Thing(u64, Option<u64>),
    /// Where to, where its things are described, and how many.
    Scene(u64, u64, u32),
}

/// Building, on its way to Direct3D.
pub fn tree(list: usize, d: &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC) {
    let to = d.DestAccelerationStructureData;
    let tree = if d.Inputs.Type == D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL {
        // SAFETY: the kind says which part of the union counts.
        Tree::Scene(to, unsafe { d.Inputs.Anonymous.InstanceDescs }, d.Inputs.NumDescs)
    } else {
        let again = d.Inputs.Flags.0 & D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE.0 != 0;
        Tree::Thing(to, again.then_some(d.SourceAccelerationStructureData))
    };
    with(|s| {
        s.trees.entry(list).or_default().push(tree);
        if let Some(o) = s.opened.get_mut(&list) {
            o.3 = true;
        }
    });
}

/// These lists go to the card: what is built, what is in the scenes, and whether that was built before.
fn grown(lists: &[usize]) {
    let trees = with(|s| lists.iter().flat_map(|l| s.trees.remove(l).unwrap_or_default()).collect::<Vec<_>>()).unwrap_or_default();
    for tree in trees {
        match tree {
            Tree::Thing(to, from) => {
                let known = with(|s| {
                    let known = from.is_none_or(|from| s.built.contains(&from));
                    s.built.insert(to);
                    known
                });
                if known == Some(false) {
                    inflight::tell("REFIT of a tree that was never built".into(), || format!("{to:x} from {from:x?}"));
                }
            }
            Tree::Scene(to, things, count) => {
                let Some(all) = inflight::instances(things, count) else {
                    inflight::tell("SCENE that can't be read".into(), || format!("{count} things at {things:x}"));
                    continue;
                };
                let missing = with(|s| {
                    s.scenes.insert(to, all.len());
                    all.iter().filter(|(tree, _)| *tree != 0 && !s.built.contains(tree)).copied().collect::<Vec<_>>()
                });
                for (tree, mask) in missing.unwrap_or_default() {
                    let buffer = buffers(&[tree]).first().copied().flatten().and_then(describe);
                    inflight::tell(format!("SCENE with a tree that was never built, mask {mask:x}"), || {
                        format!("{tree:x} in {}, one of {} things", buffer.unwrap_or_else(|| "no buffer".into()), all.len())
                    });
                }
            }
        }
    }
}

/// How many things there are in a scene.
pub fn things_in(scene: u64) -> Option<usize> {
    with(|s| s.scenes.get(&scene).copied()).flatten()
}

/// Which buffers lie at these addresses.
pub fn buffers(places: &[u64]) -> Vec<Option<usize>> {
    let find = |s: &State, place: u64| {
        let (start, thing) = s.places.range(..=place).next_back()?;
        let (_, _, size) = s.things.get(thing)?;
        (place < start + size).then_some(*thing)
    };
    with(|s| places.iter().map(|p| find(s, *p)).collect()).unwrap_or_default()
}

/// How often something is held on to.
pub fn holds(thing: usize) -> u32 {
    let raw = thing as *mut c_void;
    // SAFETY: it is in the list of living things, and the count is put back right away.
    unsafe {
        let table = raw.cast::<*const usize>().read();
        let add: unsafe extern "system" fn(P) -> u32 = transmute(table.add(1).read());
        let release: unsafe extern "system" fn(P) -> u32 = transmute(RELEASE.load(Relaxed));
        add(raw);
        release(raw)
    }
}

/// The nearest buffers below and above an address.
pub fn around(place: u64) -> String {
    with(|s| {
        let tell = |e: Option<(&u64, &usize)>| {
            e.map_or("-".into(), |(start, thing)| format!("{start:x} {}", s.things.get(thing).map_or("?", |t| t.0.as_str())))
        };
        format!("below: {}, above: {}", tell(s.places.range(..=place).next_back()), tell(s.places.range(place + 1..).next()))
    })
    .unwrap_or_default()
}

/// Where a buffer is, and how large.
pub fn extent(thing: usize) -> Option<(u64, u64)> {
    with(|s| s.things.get(&thing).map(|t| (t.1, t.2))).flatten().filter(|e| e.0 != 0)
}

/// What a texture or buffer is, or was.
pub fn describe(thing: usize) -> Option<String> {
    with(|s| s.things.get(&thing).map(|t| t.0.clone())).flatten()
}

/// The three nearest callers.
fn short() -> String {
    callers().split(' ').filter(|c| !c.starts_with("probe.dll")).take(3).collect::<Vec<_>>().join(" ")
}

pub fn callers() -> String {
    let mut frames = [std::ptr::null_mut::<c_void>(); 14];
    // SAFETY: room for the addresses.
    let n = unsafe { RtlCaptureStackBackTrace(2, &mut frames, None) } as usize;
    frames[..n].iter().map(|f| crate::crash::place(*f as usize)).collect::<Vec<_>>().join(" ")
}

/// Starts looking. The queue is the one that draws.
pub fn follow(queue: &ID3D12CommandQueue) {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if state.is_some() {
        return;
    }
    *state = Some(State {
        queues: HashMap::new(),
        main: queue.as_raw() as usize,
        lists: HashMap::new(),
        used: HashMap::new(),
        tick: 0,
        ends: [0; TICKS],
        done: [0; TICKS],
        thrown: HashMap::new(),
        classes: HashMap::new(),
        recordings: 0,
        forgotten: 0,
        recording: HashMap::new(),
        submitted: HashMap::new(),
        things: HashMap::new(),
        places: BTreeMap::new(),
        uses: HashMap::new(),
        gone: [0; 4],
        large: HashMap::new(),
        counts: Counts::default(),
        told: 0,
        copies: HashMap::new(),
        late: HashMap::new(),
        first: HashMap::new(),
        ages: [0; 12],
        oldest: 0.0,
        letters: BTreeMap::new(),
        states: States::default(),
        bytes: HashMap::new(),
        graves: HashMap::new(),
        nameless: 0,
        trees: HashMap::new(),
        opened: HashMap::new(),
        old: BTreeMap::new(),
        built: Default::default(),
        scenes: HashMap::new(),
    });
    drop(state);
    let start = module::game().base;
    // SAFETY: live objects, methods at their places in the interfaces, and functions of this version of the game.
    let done = unsafe {
        let mut device = None::<ID3D12Device>;
        let made = queue.GetDevice(&mut device).ok().and(device).and_then(|d| {
            let memory: ID3D12CommandAllocator = d.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).ok()?;
            let list: ID3D12GraphicsCommandList = d.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &memory, None).ok()?;
            list.Close().ok()?;
            Some((memory, list))
        });
        let Some((memory, list)) = made else { return log!("early: no command list") };
        let set = |object: *mut c_void, index: usize, detour: usize, original: &AtomicUsize| {
            original.store(object.cast::<*const usize>().read().add(index).read(), Relaxed);
            hook::method(object, index, detour);
        };
        set(queue.as_raw(), 10, execute as *const () as usize, &EXECUTE);
        set(list.as_raw(), 10, reset_list as *const () as usize, &RESET_LIST);
        set(memory.as_raw(), 8, reset_memory as *const () as usize, &RESET_MEMORY);
        set(memory.as_raw(), 2, release_memory as *const () as usize, &RELEASE_MEMORY);
        follow_things(queue, &list);
        hook::function_into(start + THROW, throw as *const () as usize, &THROW_ORIGINAL)
            .and_then(|_| hook::function_into(start + TICK, tick as *const () as usize, &TICK_ORIGINAL))
            .and_then(|_| hook::place(start + DELETE, delete))
            .and_then(|_| hook::place(start + CONSTANTS, constants))
    };
    log!("early: {done:?}");
}

unsafe extern "system" fn execute(queue: *mut c_void, count: u32, lists: *const *mut c_void) {
    // SAFETY: the arguments of the call that this stands in for.
    unsafe {
        let original: unsafe extern "system" fn(*mut c_void, u32, *const *mut c_void) = transmute(EXECUTE.load(Relaxed));
        // The probe's own lists come from inside of the original.
        if INSIDE.replace(true) {
            return original(queue, count, lists);
        }
        // So that the numbers come in the order of the submissions. Not the other lock: a mod may let go of things in there.
        let order = ORDER.lock().unwrap_or_else(|e| e.into_inner());
        grown(&(0..count as usize).map(|i| lists.add(i).read() as usize).collect::<Vec<_>>());
        original(queue, count, lists);
        with(|s| {
            let key = queue as usize;
            if !s.queues.contains_key(&key) {
                let Some(q) = ID3D12CommandQueue::from_raw_borrowed(&queue) else { return };
                let mut device = None::<ID3D12Device>;
                let fence = q.GetDevice(&mut device).ok().and(device).and_then(|d| d.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok());
                let Some(fence) = fence else { return };
                s.queues.insert(key, Queue { queue: q.clone(), fence, given: 0 });
            }
            let Some(q) = s.queues.get_mut(&key) else { return };
            q.given += 1;
            let _ = q.queue.Signal(&q.fence, q.given);
            let given = q.given;
            for i in 0..count as usize {
                let list = lists.add(i).read() as usize;
                if let Some((since, tick, by, trees)) = s.opened.remove(&list) {
                    let (ms, ticks) = (since.elapsed().as_secs_f32() * 1000.0, s.tick - tick);
                    if ticks >= 3 {
                        let who = by.split(' ').filter(|c| c.starts_with("eldenring")).take(6).collect::<Vec<_>>().join(" ");
                        let old = s.old.entry(format!("{}{who}", if trees { "WITH TREES " } else { "" })).or_default();
                        *old = (old.0 + 1, old.1.max(ms), old.2.max(ticks), callers());
                    }
                }
                s.states.execute(list);
                if let Some(recording) = s.recording.get(&list) {
                    s.submitted.insert(*recording, (key, given));
                    if let Some(since) = s.first.remove(recording) {
                        let ms = since.elapsed().as_secs_f32() * 1000.0;
                        const STEPS: [f32; 11] = [2.0, 5.0, 10.0, 20.0, 30.0, 50.0, 75.0, 100.0, 200.0, 400.0, 1000.0];
                        s.ages[STEPS.iter().position(|step| ms <= *step).unwrap_or(11)] += 1;
                        s.oldest = s.oldest.max(ms);
                    }
                    if let Some(since) = s.late.remove(recording) {
                        log!("early: LATE recording {recording} of list {list:x} is handed over {} frames after that", s.tick - since);
                    }
                }
                if let Some(memory) = s.lists.get(&list) {
                    s.used.insert(*memory, (key, given));
                }
            }
        });
        drop(order);
        INSIDE.set(false);
    }
}

unsafe extern "system" fn reset_list(list: *mut c_void, memory: *mut c_void, pipeline: *mut c_void) -> i32 {
    let by = callers();
    with(|s| {
        s.opened.insert(list as usize, (std::time::Instant::now(), s.tick, by, false));
        if let Some(since) = s.recording.get(&(list as usize)).and_then(|r| s.late.remove(r)) {
            log!("early: LATE list {list:p} is recorded anew {} frames after that, never handed over", s.tick - since);
        }
        s.states.begin(list as usize);
        s.trees.remove(&(list as usize));
        s.lists.insert(list as usize, memory as usize);
        s.recordings += 1;
        s.recording.insert(list as usize, s.recordings);
    });
    // SAFETY: as above.
    unsafe {
        let original: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> i32 = transmute(RESET_LIST.load(Relaxed));
        original(list, memory, pipeline)
    }
}

fn look(memory: usize, what: &str) {
    let early = with(|s| {
        s.counts.resets += 1;
        let (queue, value) = s.used.get(&memory).copied()?;
        let finished = s.finished(queue);
        (value > finished).then(|| {
            s.counts.early_resets += 1;
            s.told += 1;
            (s.told, value - finished)
        })
    });
    if let Some(Some((told, by))) = early
        && told <= 12
    {
        log!("early: memory of a command list {what}, {by} submissions too early, by {}", callers());
    }
}

/// The calls of a list that name something the card is going to read or write.
fn calls() -> [(usize, usize); 14] {
    [
        (15, copy_buffer as *const () as usize),
        (16, copy_texture as *const () as usize),
        (17, copy as *const () as usize),
        (26, barrier as *const () as usize),
        (37, root::<37> as *const () as usize),
        (38, root::<38> as *const () as usize),
        (39, root::<39> as *const () as usize),
        (40, root::<40> as *const () as usize),
        (41, root::<41> as *const () as usize),
        (42, root::<42> as *const () as usize),
        (43, indices as *const () as usize),
        (44, vertices as *const () as usize),
        (59, indirect as *const () as usize),
        (72, build as *const () as usize),
    ]
}

static ORIGINALS: [AtomicUsize; 80] = [const { AtomicUsize::new(0) }; 80];
static CREATE: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
static RELEASE: AtomicUsize = AtomicUsize::new(0);

unsafe fn follow_things(queue: &ID3D12CommandQueue, list: &ID3D12GraphicsCommandList) {
    // SAFETY: as in `follow`; the same table serves the newer interfaces of a list.
    unsafe {
        let mut device = None::<ID3D12Device>;
        let Some(device) = queue.GetDevice(&mut device).ok().and(device) else { return };
        for (index, detour) in calls() {
            ORIGINALS[index].store(list.as_raw().cast::<*const usize>().read().add(index).read(), Relaxed);
            hook::method(list.as_raw(), index, detour);
        }
        CREATE_HEAP.store(device.as_raw().cast::<*const usize>().read().add(28).read(), Relaxed);
        hook::method(device.as_raw(), 28, new_heap as *const () as usize);
        for (i, (index, detour)) in [(27, committed as *const () as usize), (29, placed as *const () as usize), (12, new_list as *const () as usize)].into_iter().enumerate() {
            CREATE[i].store(device.as_raw().cast::<*const usize>().read().add(index).read(), Relaxed);
            hook::method(device.as_raw(), index, detour);
        }
    }
}

macro_rules! call {
    ($index:expr, ($($type:ty),*), ($($arg:expr),*)) => {{
        // SAFETY: the arguments of the call that this stands in for.
        unsafe {
            let f: unsafe extern "system" fn($($type),*) = transmute(ORIGINALS[$index].load(Relaxed));
            f($($arg),*)
        }
    }};
}

impl State {
    fn use_thing(&mut self, list: usize, thing: usize, how: &'static str) {
        if thing != 0
            && let Some(recording) = self.recording.get(&list)
        {
            self.uses.insert(thing, (list, *recording, how));
            if how == "copy" {
                self.copies.insert(thing, (self.tick, callers()));
                self.first.entry(*recording).or_insert_with(std::time::Instant::now);
            }
            if self.things.get(&thing).is_some_and(|(text, _, width)| *width >= 4096 && text.contains(" f53 ")) {
                self.large.insert(thing, (self.tick, callers()));
            }
        }
    }

    fn use_place(&mut self, list: usize, place: u64, how: &'static str) {
        if let Some((start, thing)) = self.places.range(..=place).next_back()
            && let Some((_, _, size)) = self.things.get(thing)
            && place < start + size
        {
            let thing = *thing;
            self.use_thing(list, thing, how);
        }
    }
}

type P = *mut c_void;

unsafe extern "system" fn copy_buffer(list: P, to: P, a: u64, from: P, b: u64, size: u64) {
    let source = with(|s| {
        [to, from].iter().for_each(|t| s.use_thing(list as usize, *t as usize, "copy"));
        s.things.get(&(from as usize)).map(|t| t.1)
    });
    if let Some(Some(start)) = source {
        inflight::memory(list as usize, start + b, size, "copy");
    }
    inflight::fill(list as usize, to as usize);
    call!(15, (P, P, u64, P, u64, u64), (list, to, a, from, b, size))
}

unsafe extern "system" fn copy_texture(list: P, to: *const usize, x: u32, y: u32, z: u32, from: *const usize, part: P) {
    // SAFETY: both structures begin with the resource.
    let both = unsafe { [to.read(), from.read()] };
    // SAFETY: a texture is named with the number of its part, behind the kind.
    let parts = unsafe { [to, from].map(|l| if l.cast::<i32>().add(2).read() == 0 { l.cast::<u32>().add(4).read() } else { u32::MAX }) };
    if parts[1] == u32::MAX
        && let Some(Some(start)) = with(|s| s.things.get(&both[1]).map(|t| t.1))
    {
        // SAFETY: a place in a buffer has its offset there.
        inflight::memory(list as usize, start + unsafe { from.add(2).read() } as u64, 4096, "copy to a texture");
    }
    with(|s| {
        both.iter().for_each(|t| s.use_thing(list as usize, *t, "copy"));
        s.states.needs(list as usize, both[0], parts[0], D3D12_RESOURCE_STATE_COPY_DEST.0, short);
        s.states.needs(list as usize, both[1], parts[1], D3D12_RESOURCE_STATE_COPY_SOURCE.0, short);
    });
    call!(16, (P, *const usize, u32, u32, u32, *const usize, P), (list, to, x, y, z, from, part))
}

unsafe extern "system" fn copy(list: P, to: P, from: P) {
    with(|s| {
        [to, from].iter().for_each(|t| s.use_thing(list as usize, *t as usize, "copy"));
        s.states.needs(list as usize, to as usize, u32::MAX, D3D12_RESOURCE_STATE_COPY_DEST.0, short);
        s.states.needs(list as usize, from as usize, u32::MAX, D3D12_RESOURCE_STATE_COPY_SOURCE.0, short);
    });
    call!(17, (P, P, P), (list, to, from))
}

unsafe extern "system" fn barrier(list: P, count: u32, barriers: *const D3D12_RESOURCE_BARRIER) {
    with(|s| {
        for i in 0..count as usize {
            // SAFETY: as many as the caller says. The first field of transitions and of barriers for writing is the resource.
            let (kind, thing) = unsafe { ((*barriers.add(i)).Type, (&raw const (*barriers.add(i)).Anonymous).cast::<usize>().read()) };
            if kind != D3D12_RESOURCE_BARRIER_TYPE_ALIASING {
                s.use_thing(list as usize, thing, "barrier");
            }
            // SAFETY: as above, for transitions. The first half of a split one says nothing new.
            unsafe {
                let b = &*barriers.add(i);
                if kind == D3D12_RESOURCE_BARRIER_TYPE_TRANSITION && b.Flags != D3D12_RESOURCE_BARRIER_FLAG_BEGIN_ONLY {
                    let t = &b.Anonymous.Transition;
                    s.states.transition(list as usize, thing, t.Subresource, t.StateBefore.0, t.StateAfter.0, short);
                }
            }
        }
    });
    call!(26, (P, u32, *const D3D12_RESOURCE_BARRIER), (list, count, barriers))
}

unsafe extern "system" fn root<const INDEX: usize>(list: P, slot: u32, place: u64) {
    with(|s| s.use_place(list as usize, place, "root view"));
    call!(INDEX, (P, u32, u64), (list, slot, place))
}

unsafe extern "system" fn indices(list: P, view: *const D3D12_INDEX_BUFFER_VIEW) {
    // SAFETY: null or valid.
    if let Some(v) = unsafe { view.as_ref() } {
        with(|s| s.use_place(list as usize, v.BufferLocation, "indices"));
        inflight::indices(list as usize, v.BufferLocation, if v.Format.0 == 57 { 2 } else { 4 });
    }
    call!(43, (P, *const D3D12_INDEX_BUFFER_VIEW), (list, view))
}

unsafe extern "system" fn vertices(list: P, first: u32, count: u32, views: *const D3D12_VERTEX_BUFFER_VIEW) {
    if !views.is_null() {
        // SAFETY: as many as the caller says.
        let views = unsafe { std::slice::from_raw_parts(views, count as usize) };
        with(|s| views.iter().for_each(|v| s.use_place(list as usize, v.BufferLocation, "vertices")));
        if let Some(v) = views.first().filter(|_| first == 0) {
            inflight::corners(list as usize, v.BufferLocation, v.StrideInBytes as u64);
        }
    }
    call!(44, (P, u32, u32, *const D3D12_VERTEX_BUFFER_VIEW), (list, first, count, views))
}

unsafe extern "system" fn indirect(list: P, signature: P, most: u32, arguments: P, at: u64, count: P, count_at: u64) {
    with(|s| [arguments, count].map(|t| s.use_thing(list as usize, t as usize, "INDIRECT")));
    call!(59, (P, P, u32, P, u64, P, u64), (list, signature, most, arguments, at, count, count_at))
}

unsafe extern "system" fn build(list: P, what: *const D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC, count: u32, more: P) {
    // SAFETY: a valid description.
    let d = unsafe { &*what };
    if d.Inputs.Type == D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL && d.Inputs.DescsLayout == D3D12_ELEMENTS_LAYOUT_ARRAY {
        // SAFETY: the kind says which of them it is.
        inflight::scene(list as usize, d.DestAccelerationStructureData, unsafe { d.Inputs.Anonymous.InstanceDescs }, d.Inputs.NumDescs);
    }
    if d.Inputs.Type == D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL {
        let again = d.Inputs.Flags.0 & D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE.0 != 0;
        let by = callers().split(' ').filter(|c| c.starts_with("eldenring")).take(5).collect::<Vec<_>>().join(" ");
        *BUILDERS.lock().unwrap_or_else(|e| e.into_inner()).entry((again, by)).or_default() += 1;
        for (place, what) in [
            (d.DestAccelerationStructureData, "BUILD to"),
            (d.SourceAccelerationStructureData, "BUILD from"),
            (d.ScratchAccelerationStructureData, "BUILD scratch"),
        ] {
            inflight::place(list as usize, place, what, || format!("again {again}, {} parts, by {}", d.Inputs.NumDescs, callers()));
        }
        let (mut parts, mut shape) = (Vec::new(), Vec::new());
        for k in 0..d.Inputs.NumDescs as usize {
            // SAFETY: as many parts as the call says, in one of the two ways, and the kind says which part of the union counts.
            unsafe {
                let part = if d.Inputs.DescsLayout == D3D12_ELEMENTS_LAYOUT_ARRAY {
                    &*d.Inputs.Anonymous.pGeometryDescs.add(k)
                } else {
                    &**d.Inputs.Anonymous.ppGeometryDescs.add(k)
                };
                shape.push(if part.Type == D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES {
                    let t = &part.Anonymous.Triangles;
                    let (flags, formats) = (part.Flags.0 as u32, [t.IndexFormat.0 as u32, t.VertexFormat.0 as u32]);
                    [t.IndexCount, t.VertexCount, flags, formats[0], formats[1], u32::from(t.IndexBuffer != 0), u32::from(t.Transform3x4 != 0)]
                } else {
                    [0, 0, part.Flags.0 as u32, 0, 0, 0, 2]
                });
                if part.Type == D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES {
                    let t = &part.Anonymous.Triangles;
                    if t.VertexCount > 0 {
                        parts.push(inflight::Part {
                            indices: t.IndexBuffer,
                            count: t.IndexCount,
                            wide: t.IndexFormat == DXGI_FORMAT_R32_UINT,
                            corners: t.VertexBuffer.StartAddress,
                            step: t.VertexBuffer.StrideInBytes,
                            corner_count: t.VertexCount,
                            format: t.VertexFormat.0,
                        });
                        inflight::place(list as usize, t.VertexBuffer.StartAddress, "BUILD corners", || triangles(t, k, again));
                        inflight::place(list as usize, t.IndexBuffer, "BUILD indices", || triangles(t, k, again));
                        inflight::place(list as usize, t.Transform3x4, "BUILD transform", || triangles(t, k, again));
                    }
                }
            }
        }
        inflight::tree(list as usize, || {
            let mut sizes = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
            // SAFETY: a live list, and the inputs of this very call.
            unsafe {
                let mut device = None::<ID3D12Device5>;
                if let Some(list) = ID3D12GraphicsCommandList::from_raw_borrowed(&list)
                    && list.GetDevice(&mut device).is_ok()
                    && let Some(device) = device
                {
                    device.GetRaytracingAccelerationStructurePrebuildInfo(&d.Inputs, &mut sizes);
                }
            }
            let scratch = if again { sizes.UpdateScratchDataSizeInBytes } else { sizes.ScratchDataSizeInBytes };
            let ranges = vec![
                (d.DestAccelerationStructureData, sizes.ResultDataMaxSizeInBytes, "results"),
                (d.ScratchAccelerationStructureData, scratch, "scratch memory"),
            ];
            inflight::Tree { again, ranges, parts, by: short(), shape, from: d.SourceAccelerationStructureData }
        });
    }
    with(|s| {
        s.use_place(list as usize, d.DestAccelerationStructureData, "BUILD to");
        s.use_place(list as usize, d.SourceAccelerationStructureData, "BUILD from");
        s.use_place(list as usize, d.ScratchAccelerationStructureData, "BUILD scratch");
    });
    call!(72, (P, *const D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC, u32, P), (list, what, count, more))
}

/// Writes a new texture or buffer down.
unsafe fn made(out: *const P, state: i32) {
    // SAFETY: the call that filled `out` succeeded.
    unsafe {
        let Some(thing) = out.as_ref().filter(|t| !t.is_null()) else { return };
        let Some(resource) = ID3D12Resource::from_raw_borrowed(thing) else { return };
        if RELEASE.load(Relaxed) == 0 {
            RELEASE.store(thing.cast::<*const usize>().read().add(2).read(), Relaxed);
            hook::method(*thing, 2, release as *const () as usize);
        }
        let d = resource.GetDesc();
        let buffer = d.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER;
        let place = if buffer { resource.GetGPUVirtualAddress() } else { 0 };
        let text = if buffer { format!("buffer {} at {place:x}", d.Width) } else { format!("{}x{}x{} f{} F{}", d.Width, d.Height, d.DepthOrArraySize, d.Format.0, d.Flags.0) };
        let mut device = None::<ID3D12Device>;
        let bytes = resource.GetDevice(&mut device).ok().and(device).map_or(0, |device| device.GetResourceAllocationInfo(0, &[d]).SizeInBytes);
        with(|s| {
            s.bytes.insert(*thing as usize, bytes);
            s.states.made(*thing as usize, state, buffer, &text);
            if buffer {
                s.places.insert(place, *thing as usize);
            }
            s.uses.remove(&(*thing as usize));
            inflight::born(*thing as usize);
            comings::line(|| format!("+ {:x} {text} takes {bytes} by {}", *thing as usize, callers()));
            s.things.insert(*thing as usize, (text, place, d.Width));
        });
    }
}

unsafe extern "system" fn committed(device: P, heap: P, flags: i32, desc: P, state: i32, clear: P, id: P, out: *mut P) -> i32 {
    // SAFETY: as above.
    unsafe {
        let f: unsafe extern "system" fn(P, P, i32, P, i32, P, P, *mut P) -> i32 = transmute(CREATE[0].load(Relaxed));
        let result = f(device, heap, flags, desc, state, clear, id, out);
        if result >= 0 && !out.is_null() {
            made(out, state);
        }
        result
    }
}

unsafe extern "system" fn placed(device: P, heap: P, at: u64, desc: P, state: i32, clear: P, id: P, out: *mut P) -> i32 {
    // SAFETY: as above.
    unsafe {
        let f: unsafe extern "system" fn(P, P, u64, P, i32, P, P, *mut P) -> i32 = transmute(CREATE[1].load(Relaxed));
        let result = f(device, heap, at, desc, state, clear, id, out);
        if result >= 0 && !out.is_null() {
            made(out, state);
            let thing = out.read() as usize;
            comings::line(|| format!("in {thing:x} heap {:x} at {at:x}", heap as usize));
            with_heaps(|h| _ = h.entry(heap as usize).or_default().insert(thing));
        }
        result
    }
}

static CREATE_HEAP: AtomicUsize = AtomicUsize::new(0);
static RELEASE_HEAP: AtomicUsize = AtomicUsize::new(0);
/// What lies in each heap.
static HEAPS: Mutex<Option<HashMap<usize, HashSet<usize>>>> = Mutex::new(None);

fn with_heaps<R>(work: impl FnOnce(&mut HashMap<usize, HashSet<usize>>) -> R) -> R {
    work(HEAPS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default())
}

/// Which of these are still there.
pub fn living(things: &[usize]) -> Vec<(usize, String)> {
    with(|s| things.iter().filter_map(|t| s.things.get(t).map(|k| (*t, k.0.clone()))).collect()).unwrap_or_default()
}

unsafe extern "system" fn new_heap(device: P, desc: P, id: P, out: *mut P) -> i32 {
    // SAFETY: as above.
    unsafe {
        let f: unsafe extern "system" fn(P, P, P, *mut P) -> i32 = transmute(CREATE_HEAP.load(Relaxed));
        let result = f(device, desc, id, out);
        if result >= 0
            && let Some(heap) = out.as_ref().filter(|h| !h.is_null())
        {
            if RELEASE_HEAP.load(Relaxed) == 0 {
                RELEASE_HEAP.store(heap.cast::<*const usize>().read().add(2).read(), Relaxed);
                hook::method(*heap, 2, release_heap as *const () as usize);
            }
            comings::line(|| format!("H+ {:x} {} bytes by {}", *heap as usize, desc.cast::<u64>().read(), callers()));
            with_heaps(|h| _ = h.insert(*heap as usize, Default::default()));
        }
        result
    }
}

unsafe extern "system" fn release_heap(heap: P) -> u32 {
    // SAFETY: as above. The count is put back right away.
    unsafe {
        let table = heap.cast::<*const usize>().read();
        let add: unsafe extern "system" fn(P) -> u32 = transmute(table.add(1).read());
        let release: unsafe extern "system" fn(P) -> u32 = transmute(RELEASE_HEAP.load(Relaxed));
        add(heap);
        if release(heap) == 1 {
            comings::line(|| format!("H- {:x} by {}", heap as usize, callers()));
            let things = with_heaps(|h| h.remove(&(heap as usize))).unwrap_or_default();
            inflight::heap_gone(things.into_iter().collect());
        }
        release(heap)
    }
}

/// A new list is open from the start.
unsafe extern "system" fn new_list(device: P, node: u32, kind: i32, memory: P, pipeline: P, id: P, out: *mut P) -> i32 {
    // SAFETY: as above.
    unsafe {
        let f: unsafe extern "system" fn(P, u32, i32, P, P, P, *mut P) -> i32 = transmute(CREATE[2].load(Relaxed));
        let result = f(device, node, kind, memory, pipeline, id, out);
        if result >= 0
            && let Some(list) = out.as_ref().map(|l| *l as usize)
        {
            with(|s| {
                s.states.begin(list);
                s.lists.insert(list, memory as usize);
                s.recordings += 1;
                s.recording.insert(list, s.recordings);
            });
        }
        result
    }
}

unsafe extern "system" fn release(thing: P) -> u32 {
    inflight::again(thing as usize);
    // Written down before it is gone: another thread may get something new in the same place right after that.
    let last = holds(thing as usize) == 1;
    if last {
        inflight::gone(thing as usize);
        with_heaps(|h| h.values_mut().for_each(|all| _ = all.remove(&(thing as usize))));
        let tell = with(|s| {
            let key = thing as usize;
            s.states.gone(key);
            comings::line(|| {
                let used = s.uses.get(&key).map(|(list, recording, how)| format!("recording {recording} of list {list:x}, {how}"));
                format!("- {key:x} last use {} by {}", used.unwrap_or("none".into()), callers())
            });
            let (what, place, width) = s.things.remove(&key)?;
            if place != 0 {
                let gone: Vec<u64> = s.built.range(place..place + width).copied().collect();
                gone.iter().for_each(|t| _ = s.built.remove(t));
            }
            let size = s.bytes.remove(&key).unwrap_or(0);
            let end = s.letters.entry(callers().split(' ').take(2).collect::<Vec<_>>().join(" ")).or_default();
            end.0 += 1;
            end.1 += size;
            if place != 0 && s.places.get(&place) == Some(&key) {
                s.places.remove(&place);
            }
            s.gone[0] += 1;
            let (list, recording, how) = s.uses.remove(&key)?;
            let copy = s.copies.remove(&key);
            let state = match s.submitted.get(&recording) {
                None if recording > s.forgotten && s.recording.get(&list) == Some(&recording) => "whose list isn't handed over yet",
                None => return None,
                Some((queue, value)) if *value > s.finished(*queue) => "whose list isn't finished",
                // Some frames ago, when the engine by itself would have done this.
                Some((queue, value)) if *queue == s.main && s.tick > LONGER && *value > s.done[(s.tick - LONGER) as usize % TICKS] => {
                    "WITHOUT THE WAIT its list wouldn't be finished"
                }
                Some(_) => return None,
            };
            s.gone[if state.ends_with("yet") { 1 } else if state.starts_with("whose") { 2 } else { 3 }] += 1;
            s.told += 1;
            let large = s.large.remove(&key).map(|(tick, who)| format!(" LARGE last used {} frames ago by {who}", s.tick - tick)).unwrap_or_default();
            let real = state.starts_with("whose") && s.gone[1] + s.gone[2] <= 60;
            let copy = if state.ends_with("yet") {
                s.late.insert(recording, s.tick);
                copy.map(|(tick, who)| format!(" (recording {recording} of list {list:x}, {} frames ago by {who})", s.tick - tick)).unwrap_or_default()
            } else {
                String::new()
            };
            (s.told <= 20 || real || !large.is_empty()).then(|| format!("{what}, last use {how}, {state}{large}{copy}"))
        });
        if let Some(Some(text)) = tell {
            log!("early: GONE {text}, by {}", callers());
        }
    }
    // SAFETY: as above.
    unsafe {
        let f: unsafe extern "system" fn(P) -> u32 = transmute(RELEASE.load(Relaxed));
        f(thing)
    }
}

unsafe extern "system" fn reset_memory(memory: *mut c_void) -> i32 {
    look(memory as usize, "reset");
    // SAFETY: as above.
    unsafe {
        let original: unsafe extern "system" fn(*mut c_void) -> i32 = transmute(RESET_MEMORY.load(Relaxed));
        original(memory)
    }
}

unsafe extern "system" fn release_memory(memory: *mut c_void) -> u32 {
    // SAFETY: as above.
    let left = unsafe {
        let original: unsafe extern "system" fn(*mut c_void) -> u32 = transmute(RELEASE_MEMORY.load(Relaxed));
        original(memory)
    };
    if left == 0 {
        look(memory as usize, "deleted");
        with(|s| s.used.remove(&(memory as usize)));
    }
    left
}

unsafe extern "system" fn throw(list: usize, pair: *const [usize; 2]) {
    // SAFETY: the engine hands over a thing and what deletes it.
    unsafe {
        let thing = pair.read()[0];
        with(|s| s.thrown.entry(thing).or_default().push_back(s.tick));
        let original: unsafe extern "system" fn(usize, *const [usize; 2]) = transmute(THROW_ORIGINAL.load(Relaxed));
        original(list, pair);
    }
}

unsafe extern "system" fn tick(pile: usize) {
    with(|s| {
        let (at, main) = (s.tick, s.main);
        let done = s.finished(main).min(u64::MAX - 1);
        s.ends[at as usize % TICKS] = s.queues.get(&main).map_or(0, |q| q.given);
        s.done[at as usize % TICKS] = done;
        let unfinished = (0..=at.min(9)).take_while(|back| s.ends[(at - back) as usize % TICKS] > done).count();
        s.counts.unfinished[unfinished.min(9)] += 1;
        s.counts.ticks += 1;
    });
    // SAFETY: as above.
    unsafe {
        let original: unsafe extern "system" fn(usize) = transmute(TICK_ORIGINAL.load(Relaxed));
        original(pile);
    }
    with(|s| s.tick += 1);
}

/// Constants whose descriptor is nowhere. The game would crash. What they are is written down, and they stay as they are.
unsafe extern "system" fn constants(registers: &mut Registers) {
    let thing = registers.rbp as usize;
    // SAFETY: the object that the engine reads right after this.
    if unsafe { ((thing + 0x48) as *const usize).read() } != 0 {
        return;
    }
    // SAFETY: as above.
    let words = unsafe { std::slice::from_raw_parts(thing as *const u64, 14) };
    let story = with(|s| {
        s.nameless += 1;
        let deleted = s.graves.get(&thing).map(|(who, tick, waited)| format!("{who}, deleted {} frames ago after {waited} on the pile", s.tick - tick));
        (s.nameless, deleted.unwrap_or_else(|| "never deleted".into()))
    });
    if let Some((n, story)) = story
        && n <= 30
    {
        log!("early: CONSTANTS without a descriptor: {thing:x} {} {story}: {words:x?}, by {}", rtti::class_of(thing).unwrap_or_default(), callers());
        elden_common::log::flush();
    }
}

/// Right before a thing is deleted.
unsafe extern "system" fn delete(registers: &mut Registers) {
    // SAFETY: the entry that the engine is about to read.
    let [thing, by] = unsafe { (registers.rbx as *const [usize; 2]).read() };
    let tell = with(|s| {
        s.counts.deleted += 1;
        let ticks = s.thrown.get_mut(&thing)?;
        let thrown = ticks.pop_front()?;
        if ticks.is_empty() {
            s.thrown.remove(&thing);
        }
        let now = s.tick;
        if s.graves.len() > 200_000 {
            s.graves.retain(|_, (_, tick, _)| *tick + 2000 > now);
        }
        let class = |o: usize| rtti::class_of(o).unwrap_or_default().replace("@GXBS@@", "").replace(".?AV", "");
        s.graves.insert(thing, (format!("{} by {}", class(thing), class(by)), now, now - thrown));
        let end = |tick: u64| s.ends[tick as usize % TICKS];
        let real = s.done[now as usize % TICKS];
        let alone = s.done[now.saturating_sub(LONGER) as usize % TICKS];
        let ends = [end(thrown), if thrown < now { end(thrown + 1) } else { u64::MAX }];
        for i in 0..2 {
            s.counts.alone[i] += u32::from(ends[i] > alone);
            s.counts.real[i] += u32::from(ends[i] > real);
        }
        let early = [ends[0] > alone, ends[1] > alone, ends[0] > real];
        early.contains(&true).then_some((early, now - thrown))
    });
    if let Some(Some((early, after))) = tell {
        let class = |o: usize| rtti::class_of(o).unwrap_or_default().replace("@GXBS@@", "").replace(".?AV", "");
        let name = format!("{} by {} after {after}", class(thing), class(by));
        with(|s| {
            let counts = s.classes.entry(name).or_default();
            for i in 0..3 {
                counts[i] += u32::from(early[i]);
            }
        });
    }
}

/// The classes of all that would have been let go too early or was, the most first.
pub fn classes() {
    for ((again, by), n) in std::mem::take(&mut *BUILDERS.lock().unwrap_or_else(|e| e.into_inner())) {
        log!("early: TREES {} {n} times by {by}", if again { "fitted" } else { "built" });
    }
    with(|s| {
        s.states.report();
        for (who, (n, ms, ticks, by)) in std::mem::take(&mut s.old) {
            log!("early: OLD {n} lists, up to {ms:.0} ms and {ticks} frames, opened by {who}, handed over by {by}");
        }
        for (who, (times, bytes)) in std::mem::take(&mut s.letters) {
            log!("early: ENDS {times} things of {} MB by {who}", bytes >> 20);
        }
        log!("early: AGES up to 2, 5, 10, 20, 30, 50, 75, 100, 200, 400, 1000 ms, more: {:?}, the oldest {} ms", std::mem::take(&mut s.ages), std::mem::take(&mut s.oldest));
    });
    let mut all = with(|s| s.classes.drain().collect::<Vec<_>>()).unwrap_or_default();
    all.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    for (name, [alone, next, real]) in all.iter().take(40) {
        log!("early: {alone} (if used in the next frame {next}), as it is {real}: {name}");
    }
}

/// What was seen since the last call.
pub fn report() -> String {
    with(|s| {
        let c = std::mem::take(&mut s.counts);
        let gone = std::mem::take(&mut s.gone);
        // Only what isn't finished yet is of interest later on.
        let newest = s.recordings;
        s.forgotten = newest.saturating_sub(20000);
        let forgotten = s.forgotten;
        s.submitted.retain(|r, _| *r > forgotten);
        let unfinished = c.unfinished.iter().enumerate().filter(|(_, n)| **n > 0).map(|(i, n)| format!("{i}:{n}")).collect::<Vec<_>>().join(" ");
        format!(
            "{} frames, unfinished at their end {unfinished}; gone {}, before its list was handed over {}, was finished {}, without the wait {}; thrown away {}, too early by the engine alone {}..{}, as it is {}..{}; memory of lists taken again {}, too early {}",
            c.ticks, gone[0], gone[1], gone[2], gone[3], c.deleted, c.alone[0], c.alone[1], c.real[0], c.real[1], c.resets, c.early_resets
        )
    })
    .unwrap_or_else(|| "not looking".into())
}
