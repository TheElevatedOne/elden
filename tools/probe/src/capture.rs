//! Writes down everything the game draws in one frame: each command list in the order it was submitted, each draw with the
//! names of its shaders, its targets and what is bound to the registers its shaders read. Only with ELDEN_CAPTURE set,
//! because following every descriptor makes the game slow.
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, VecDeque},
    ffi::c_void,
    fmt::Write as _,
    mem::transmute,
    sync::{
        LazyLock, Mutex, MutexGuard,
        atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed},
    },
};

use elden_common::{
    hook, log,
    shader::{self, Place, Registers, RootSignature},
};
use windows::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
use windows::{
    Win32::Graphics::Direct3D12::*,
    core::Interface,
};

use crate::passtime;

#[path = "inflight.rs"]
pub mod inflight;

/// 0: nothing. 3 and 2: lists are followed but not written yet. 1: this frame is written.
static STAGE: AtomicU32 = AtomicU32::new(0);
/// The frame is over, and its times are being read.
const FINISHING: u32 = 9;

#[derive(Default)]
struct Pipeline {
    name: String,
    vertex: Registers,
    pixel: Registers,
}

#[derive(Clone, Copy, Default)]
struct Descriptor {
    /// Letter: b, t, u, r (target), d (depth), s, or 0.
    kind: u8,
    what: u64,
    size: u32,
    format: u32,
    /// How many textures and buffers had been deleted when it was written. One that is deleted later makes it stale, whatever
    /// comes into the same place of memory after that.
    written: u64,
}

struct Heap {
    gpu: u64,
    slots: Vec<Descriptor>,
}

struct Resource {
    pointer: usize,
    size: u64,
    upload: bool,
    /// Where the processor sees it, if it can.
    cpu: usize,
}

#[derive(Clone)]
struct Event {
    text: String,
    count: u32,
    constants: Vec<(String, u64, u32)>,
}

#[derive(Default)]
struct List {
    events: Vec<Event>,
    pipeline: usize,
    roots: [usize; 2],
    arguments: [HashMap<u32, u64>; 2],
    targets: String,
    view: String,
    /// Time stamps, each at the beginning of a group of commands.
    marks: Vec<(u32, String)>,
}

#[derive(Default)]
struct World {
    pipelines: HashMap<usize, Pipeline>,
    roots: HashMap<usize, RootSignature>,
    heaps: BTreeMap<usize, Heap>,
    resources: HashMap<usize, (u32, String)>,
    buffers: BTreeMap<u64, Resource>,
    lists: HashMap<usize, List>,
    out: String,
    submissions: u32,
    /// Draws whose name contains this get their constants written.
    wanted: String,
    file: String,
}

static WORLD: LazyLock<Mutex<World>> = LazyLock::new(Default::default);
static INCREMENTS: [AtomicUsize; 4] = [const { AtomicUsize::new(1) }; 4];

fn world() -> MutexGuard<'static, World> {
    WORLD.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn start(file: &str, wanted: &str) -> Result<String, String> {
    if ORIGINALS[0].load(Relaxed) == 0 {
        return Err("start the game with --env ELDEN_CAPTURE=1".into());
    }
    {
        let mut w = world();
        w.wanted = wanted.to_owned();
        w.file = file.to_owned();
        w.out.clear();
        w.submissions = 0;
        w.lists.clear();
    }
    STAGE.store(4, Relaxed);
    let begun = std::time::Instant::now();
    while STAGE.load(Relaxed) > 0 {
        if begun.elapsed().as_secs() > if crate::io::slow() { 600 } else { 20 } {
            return Err("no frame came".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let w = world();
    let path = crate::io::folder().join(format!("frame-{file}.txt"));
    std::fs::write(&path, &w.out).map_err(|e| e.to_string())?;
    Ok(format!("{} lines, {} submissions", w.out.lines().count(), w.submissions))
}

/// What a root argument leads to, as far as descriptors are followed at all.
pub fn explain(value: u64) -> String {
    if ORIGINALS[0].load(Relaxed) == 0 {
        return String::new();
    }
    let w = world();
    let mut constants = Vec::new();
    let mut out = w.contents(value, "", &mut constants);
    for (name, address, size) in constants {
        if let Some(bytes) = w.read(address, size.min(256) as usize) {
            let floats: Vec<f32> = bytes.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
            let _ = write!(out, "\n        {name} {floats:?}");
        }
    }
    out
}

/// A texture or buffer in words.
pub fn thing(pointer: usize) -> String {
    if ORIGINALS[0].load(Relaxed) == 0 { format!("{pointer:x}") } else { world().describe(pointer) }
}

/// Between two frames.
pub fn present() {
    watch::frame();
    if STAGE.load(Relaxed) == 1 {
        // The commands for the times must not be recorded themselves.
        STAGE.store(FINISHING, Relaxed);
        let times = passtime::report();
        let mut w = world();
        for (name, calls) in NAMES.iter().zip(&CALLS).filter(|(_, c)| c.load(Relaxed) > 0) {
            let _ = writeln!(w.out, "CALLS {name} {}", calls.load(Relaxed));
        }
        w.out += &times;
        let mut used = String::new();
        for h in w.heaps.values().filter(|h| h.gpu != 0 && h.slots.len() > 100_000) {
            let _ = write!(used, "HEAP at {:x} of {}: written", h.gpu, h.slots.len() - 1);
            let blocks: Vec<bool> = h.slots[..h.slots.len() - 1].chunks(1000).map(|c| c.iter().any(|d| d.kind != 0)).collect();
            let mut from = None;
            for (k, on) in blocks.iter().chain([&false]).enumerate() {
                match (on, from) {
                    (true, None) => from = Some(k),
                    (false, Some(f)) => {
                        let _ = write!(used, " {f}k-{k}k");
                        from = None;
                    }
                    _ => {}
                }
            }
            used.push('\n');
        }
        w.out += &used;
        for (address, b) in &w.buffers.iter().filter(|(_, b)| b.upload && b.size >= 1 << 20).map(|(a, b)| (*a, b.size)).collect::<Vec<_>>() {
            let _ = writeln!(w.out, "UPLOAD {address:x} {} MB", b >> 20);
        }
    }
    for calls in &CALLS {
        calls.store(0, Relaxed);
    }
    let _ = STAGE.try_update(Relaxed, Relaxed, |s| if s == FINISHING { Some(0) } else { s.checked_sub(1) });
}

/// With ELDEN_CAPTURE=shaders every shader and pipeline is written to the folder `shaders`.
fn dumps() -> bool {
    static WANTED: LazyLock<bool> = LazyLock::new(|| {
        let wanted = std::env::var("ELDEN_CAPTURE").is_ok_and(|v| v == "shaders");
        wanted && std::fs::create_dir_all(crate::io::folder().join("shaders")).is_ok()
    });
    *WANTED
}

fn hash(data: &[u8]) -> u64 {
    data.iter().fold(0xCBF2_9CE4_8422_2325, |h, b| (h ^ *b as u64).wrapping_mul(0x100_0000_01B3))
}

/// Writes one shader, returns the name of its file.
fn dump(code: &[u8]) -> String {
    if code.is_empty() {
        return "-".into();
    }
    let name = shader::name(code).unwrap_or_else(|| "unnamed".into());
    let short = name.rsplit(['\\', '/']).next().unwrap_or_default();
    let file = format!("{short}.{:016x}.dxil", hash(code));
    let path = crate::io::folder().join("shaders").join(&file);
    if !path.exists() {
        let _ = std::fs::write(path, code);
    }
    file
}

fn note(line: &str) {
    use std::io::Write as _;
    static FILE: LazyLock<Mutex<Option<std::fs::File>>> =
        LazyLock::new(|| Mutex::new(std::fs::File::create(crate::io::folder().join("shaders/pipelines.txt")).ok()));
    if let Some(f) = FILE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        let _ = writeln!(f, "{line}");
    }
}

thread_local! {
    /// The last calls of this thread, for the draws that were asked for.
    static TRAIL: RefCell<VecDeque<String>> = const { RefCell::new(VecDeque::new()) };
}

fn trail(text: impl FnOnce() -> String) {
    if active() {
        TRAIL.with_borrow_mut(|t| {
            if t.len() > 60 {
                t.pop_front();
            }
            t.push_back(text());
        });
    }
}

fn active() -> bool {
    (1..FINISHING).contains(&STAGE.load(Relaxed))
}

impl World {
    fn describe(&self, pointer: usize) -> String {
        match self.resources.get(&pointer) {
            Some((id, text)) => format!("#{id}({text})"),
            None if pointer == 0 => "-".into(),
            None => format!("?{pointer:x}"),
        }
    }

    fn slot(&mut self, handle: usize) -> Option<&mut Descriptor> {
        let (start, heap) = self.heaps.range_mut(..=handle).next_back()?;
        let index = (handle - start) / heap.gpu_increment();
        heap.slots.get_mut(index)
    }

    fn at_gpu(&self, address: u64, offset: u32) -> Option<Descriptor> {
        self.heaps.values().find_map(|h| {
            let size = h.slots.len() as u64 * INCREMENTS[0].load(Relaxed) as u64;
            (h.gpu != 0 && (h.gpu..h.gpu + size).contains(&address))
                .then(|| h.slots.get((address - h.gpu) as usize / INCREMENTS[0].load(Relaxed) + offset as usize).copied())?
        })
    }

    fn buffer(&self, address: u64) -> Option<(&Resource, u64)> {
        let (start, r) = self.buffers.range(..=address).next_back()?;
        (address < start + r.size).then_some((r, address - start))
    }

    fn descriptor(&self, d: Descriptor) -> String {
        match d.kind {
            b'b' => format!("cb:{:x}+{}", d.what, d.size),
            0 => "empty".into(),
            _ => format!("{}f{}", self.describe(d.what as usize), d.format),
        }
    }

    /// Bytes of a buffer that the processor can read.
    fn read(&self, address: u64, size: usize) -> Option<Vec<u8>> {
        let (resource, offset) = self.buffer(address)?;
        if !resource.upload {
            return None;
        }
        // SAFETY: an upload buffer that is still alive; mapping it again is allowed at any time.
        unsafe {
            let raw = resource.pointer as *mut c_void;
            let r = ID3D12Resource::from_raw_borrowed(&raw)?;
            let mut data = std::ptr::null_mut();
            r.Map(0, None, Some(&mut data)).ok()?;
            let bytes = std::slice::from_raw_parts(data.cast::<u8>().add(offset as usize), size).to_vec();
            r.Unmap(0, None);
            Some(bytes)
        }
    }

    /// What a root argument leads to: the first descriptors of a table, or a buffer.
    fn contents(&self, value: u64, name: &str, constants: &mut Vec<(String, u64, u32)>) -> String {
        if self.at_gpu(value, 0).is_some() {
            let mut out = String::from("table");
            for k in 0..8 {
                let Some(d) = self.at_gpu(value, k) else { break };
                if d.kind == b'b' {
                    constants.push((format!("{name}[{k}]"), d.what, d.size));
                }
                let _ = write!(out, " {}{}", if d.kind == 0 { ' ' } else { d.kind as char }, self.descriptor(d));
            }
            return out;
        }
        match self.buffer(value) {
            Some((r, offset)) => format!("{}+{offset}", self.describe(r.pointer)),
            None => format!("{value:x}"),
        }
    }

    /// What the registers of a stage hold right now.
    fn bound(&self, list: &List, side: usize, stage: u32, registers: &Registers, constants: &mut Vec<(String, u64, u32)>) -> String {
        let mut out = String::new();
        let Some(root) = self.roots.get(&list.roots[side]) else { return out };
        for &(letter, register, _) in registers.0.iter().filter(|r| r.0 != 's') {
            let Some(place) = root.place(stage, letter, register) else { continue };
            let text = match place {
                Place::Table { parameter, offset } => match list.arguments[side].get(&parameter).and_then(|a| self.at_gpu(*a, offset)) {
                    Some(d) => {
                        if d.kind == b'b' {
                            constants.push((format!("b{register}@{stage}"), d.what, d.size));
                        }
                        self.descriptor(d)
                    }
                    None => "?".into(),
                },
                Place::Address { parameter } => {
                    let a = list.arguments[side].get(&parameter).copied().unwrap_or(0);
                    if letter == 'b' {
                        constants.push((format!("b{register}@{stage}"), a, 512));
                    }
                    format!("va:{a:x}")
                }
                Place::Constants { .. } => "root".into(),
            };
            let _ = write!(out, " {letter}{register}={text}");
        }
        out
    }

    /// A time stamp on the list if what follows belongs to something else than what came before.
    fn mark(&mut self, list: usize, group: &str) {
        let Some(l) = self.lists.get_mut(&list) else { return };
        if l.marks.last().is_some_and(|(_, g)| g == group) {
            return;
        }
        if let Some(index) = passtime::stamp(list, l.marks.last().map(|m| m.0), !group.is_empty()) {
            l.marks.push((index, group.to_owned()));
        }
    }

    fn event(&mut self, list: usize, text: String, constants: Vec<(String, u64, u32)>) {
        if let Some(group) = passtime::group(&text) {
            self.mark(list, &group);
        }
        let events = &mut self.lists.entry(list).or_default().events;
        match events.last_mut() {
            Some(last) if last.text == text && constants.is_empty() => last.count += 1,
            _ => events.push(Event { text, count: 1, constants }),
        }
    }

    fn drawn(&mut self, list: usize, what: String, compute: bool) {
        let Some(l) = self.lists.get(&list) else { return self.event(list, format!("{what} (list unknown)"), Vec::new()) };
        let side = usize::from(compute);
        let mut constants = Vec::new();
        let pipeline = l.pipeline;
        if let Some(p) = self.pipelines.get_mut(&pipeline)
            && p.name == "unnamed"
            && let Some(name) = given_name(pipeline)
        {
            p.name = name;
        }
        let Some(l) = self.lists.get(&list) else { return };
        let (name, bound) = match self.pipelines.get(&l.pipeline) {
            Some(p) => {
                let bound = if compute {
                    self.bound(l, side, 0, &p.vertex, &mut constants)
                } else {
                    let ps = self.bound(l, side, 5, &p.pixel, &mut constants);
                    let vs = self.bound(l, side, 1, &p.vertex, &mut constants);
                    format!("{ps} | vs{vs}")
                };
                (p.name.clone(), bound)
            }
            None => (format!("?{:x}", l.pipeline), String::new()),
        };
        let targets = if compute { String::new() } else { format!("{} {}", l.targets, l.view) };
        // Thousands of draws of the world: the constants differ in each, so they would all be lines of their own.
        let world = name.contains("rasterize") || name.contains("Gbuf") || name.contains("_Dpt");
        let bound = if world && self.wanted.is_empty() { String::new() } else { bound };
        if self.wanted.is_empty() || !name.contains(&self.wanted) {
            constants.clear();
        } else {
            for line in TRAIL.with_borrow_mut(std::mem::take) {
                self.event(list, format!("    . {line}"), Vec::new());
            }
            self.event(list, format!("    called from {}", callers()), Vec::new());
        }
        self.event(list, format!("{}{name} {} {targets}{bound}", pass(), if world && (self.wanted.is_empty() || !name.contains(&self.wanted)) { "draw".into() } else { what }), constants);
    }

    fn write(&mut self, list: usize, place: String) {
        let Some(l) = self.lists.remove(&list) else {
            let _ = writeln!(self.out, "== list {list:x} {place}: not recorded");
            return;
        };
        let _ = writeln!(self.out, "== list {list:x} {place}: {} events", l.events.len());
        passtime::add(&l.marks);
        for e in &l.events {
            let _ = if e.count > 1 { writeln!(self.out, "  {} x{}", e.text, e.count) } else { writeln!(self.out, "  {}", e.text) };
            for (register, address, size) in &e.constants {
                let Some((resource, offset)) = self.buffer(*address) else { continue };
                if !resource.upload {
                    let _ = writeln!(self.out, "      {register}: not readable here");
                    continue;
                }
                let mut data = std::ptr::null_mut();
                // SAFETY: a live upload buffer: the list that uses it is being submitted.
                let floats: Vec<f32> = unsafe {
                    let raw = resource.pointer as *mut c_void;
                    let Some(r) = ID3D12Resource::from_raw_borrowed(&raw) else { continue };
                    if r.Map(0, None, Some(&mut data)).is_err() {
                        continue;
                    }
                    let count = (*size).min(2048).min((resource.size - offset) as u32) / 4;
                    let out = std::slice::from_raw_parts(data.cast::<u8>().add(offset as usize).cast::<f32>(), count as usize).to_vec();
                    r.Unmap(0, None);
                    out
                };
                for (i, row) in floats.chunks(4).enumerate() {
                    // Whole numbers look like tiny ones, which the game's threads treat as 0.
                    let bits: Vec<u32> = row.iter().map(|v| v.to_bits()).collect();
                    if bits.iter().any(|b| *b != 0) {
                        let whole = bits.iter().any(|b| (1..0x80_0000).contains(b));
                        let _ = if whole {
                            writeln!(self.out, "      {register}[{}] whole {bits:?}", i * 16)
                        } else {
                            writeln!(self.out, "      {register}[{}] {row:?}", i * 16)
                        };
                    }
                }
            }
        }
    }
}

impl Heap {
    fn gpu_increment(&self) -> usize {
        match self.slots.first() {
            Some(_) => INCREMENTS[self.kind()].load(Relaxed),
            None => 1,
        }
    }

    /// The heap's kind is kept in its last, unused slot.
    fn kind(&self) -> usize {
        self.slots.last().map_or(0, |d| d.size as usize)
    }
}

pub fn before_execute(lists: &[Option<ID3D12CommandList>]) {
    if !active() {
        return;
    }
    let mut w = world();
    let writes = STAGE.load(Relaxed) == 1;
    if writes {
        w.submissions += 1;
    }
    let number = w.submissions;
    for (i, list) in lists.iter().enumerate().filter_map(|(i, l)| Some((i, l.as_ref()?))) {
        let list = list.as_raw() as usize;
        if writes {
            w.write(list, format!("submission {number}.{i}"));
        } else {
            w.lists.remove(&list);
        }
    }
}

const COUNT: usize = 45;
static ORIGINALS: [AtomicUsize; COUNT] = [const { AtomicUsize::new(0) }; COUNT];

/// How often each function was called in the frame that is written.
static CALLS: [AtomicU32; COUNT] = [const { AtomicU32::new(0) }; COUNT];
const NAMES: [&str; COUNT] = [
    "CreateGraphicsPipelineState", "CreateComputePipelineState", "CreatePipelineState", "CreateDescriptorHeap", "CreateRootSignature",
    "CreateConstantBufferView", "CreateShaderResourceView", "CreateUnorderedAccessView", "CreateRenderTargetView", "CreateDepthStencilView",
    "CopyDescriptors", "CopyDescriptorsSimple", "CreateCommittedResource", "CreatePlacedResource", "CreateCommittedResource1", "Reset",
    "DrawInstanced", "DrawIndexedInstanced", "Dispatch", "CopyTextureRegion", "CopyResource", "RSSetViewports", "SetPipelineState",
    "ResourceBarrier", "SetComputeRootSignature", "SetGraphicsRootSignature", "SetComputeRootDescriptorTable",
    "SetGraphicsRootDescriptorTable", "SetComputeRootConstantBufferView", "SetGraphicsRootConstantBufferView", "OMSetRenderTargets",
    "ClearDepthStencilView", "ClearRenderTargetView", "ExecuteIndirect", "DispatchRays", "SetDescriptorHeaps",
    "SetComputeRootShaderResourceView", "SetGraphicsRootShaderResourceView", "SetComputeRootUnorderedAccessView",
    "SetGraphicsRootUnorderedAccessView",
    "BuildRaytracingAccelerationStructure", "SetPipelineState1", "CreateStateObject", "Close",
    "RSSetScissorRects",
];

/// A detour that calls the original first or last, with arguments as they are.
macro_rules! original {
    ($slot:expr, ($($type:ty),*) -> $result:ty, ($($arg:expr),*)) => {{
        CALLS[$slot].fetch_add(1, Relaxed);
        // SAFETY: filled with the function of this signature before the detour went in.
        let f: unsafe extern "system" fn($($type),*) -> $result = unsafe { transmute(ORIGINALS[$slot].load(Relaxed)) };
        unsafe { f($($arg),*) }
    }};
}

unsafe fn method(object: *const c_void, index: usize, slot: usize, detour: usize) {
    // SAFETY: a live COM object, and an index from its interface.
    unsafe {
        ORIGINALS[slot].store(object.cast::<*const usize>().read().add(index).read(), Relaxed);
        hook::method(object, index, detour);
    }
}

pub fn device(device: &ID3D12Device) {
    if std::env::var_os("ELDEN_CAPTURE").is_none() || ORIGINALS[0].load(Relaxed) != 0 {
        return;
    }
    // SAFETY: plain calls; the indices are those of ID3D12Device and ID3D12GraphicsCommandList.
    unsafe {
        for (i, kind) in [
            D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER,
            D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
            D3D12_DESCRIPTOR_HEAP_TYPE_DSV,
        ]
        .into_iter()
        .enumerate()
        {
            INCREMENTS[i].store(device.GetDescriptorHandleIncrementSize(kind) as usize, Relaxed);
        }
        let made = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).and_then(|a: ID3D12CommandAllocator| {
            let l: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &a, None)?;
            l.Close()?;
            Ok((a, l))
        });
        let Ok((_allocator, list)) = made else { return log!("capture: no command list") };
        let raw = device.as_raw();
        method(raw, 10, 0, create_graphics as *const () as usize);
        method(raw, 11, 1, create_compute as *const () as usize);
        method(raw, 47, 2, create_stream as *const () as usize);
        method(raw, 14, 3, create_heap as *const () as usize);
        method(raw, 16, 4, create_root as *const () as usize);
        method(raw, 17, 5, create_cbv as *const () as usize);
        method(raw, 18, 6, create_srv as *const () as usize);
        method(raw, 19, 7, create_uav as *const () as usize);
        method(raw, 20, 8, create_rtv as *const () as usize);
        method(raw, 21, 9, create_dsv as *const () as usize);
        method(raw, 23, 10, copy_descriptors as *const () as usize);
        method(raw, 24, 11, copy_descriptors_simple as *const () as usize);
        method(raw, 27, 12, create_committed as *const () as usize);
        method(raw, 29, 13, create_placed as *const () as usize);
        method(raw, 53, 14, create_committed1 as *const () as usize);
        let l = list.as_raw();
        method(l, 10, 15, reset as *const () as usize);
        method(l, 12, 16, draw as *const () as usize);
        method(l, 13, 17, draw_indexed as *const () as usize);
        method(l, 14, 18, dispatch as *const () as usize);
        method(l, 16, 19, copy_texture as *const () as usize);
        method(l, 17, 20, copy_resource as *const () as usize);
        method(l, 21, 21, viewports as *const () as usize);
        method(l, 22, 44, scissors as *const () as usize);
        method(l, 25, 22, set_pipeline as *const () as usize);
        method(l, 26, 23, barrier as *const () as usize);
        method(l, 29, 24, compute_root as *const () as usize);
        method(l, 30, 25, graphics_root as *const () as usize);
        method(l, 31, 26, compute_table as *const () as usize);
        method(l, 32, 27, graphics_table as *const () as usize);
        method(l, 37, 28, compute_cbv as *const () as usize);
        method(l, 38, 29, graphics_cbv as *const () as usize);
        method(l, 46, 30, targets as *const () as usize);
        method(l, 47, 31, clear_depth as *const () as usize);
        method(l, 48, 32, clear_target as *const () as usize);
        method(l, 59, 33, indirect as *const () as usize);
        method(l, 76, 34, rays as *const () as usize);
        method(l, 72, 40, build as *const () as usize);
        method(l, 75, 41, set_state_object as *const () as usize);
        method(raw, 62, 42, create_state_object as *const () as usize);
        method(l, 9, 43, close as *const () as usize);
        passtime::start(device);
        method(l, 28, 35, heaps as *const () as usize);
        method(l, 39, 36, compute_srv as *const () as usize);
        method(l, 40, 37, graphics_srv as *const () as usize);
        method(l, 41, 38, compute_uav as *const () as usize);
        method(l, 42, 39, graphics_uav as *const () as usize);
        log!("capture: following every descriptor");
    }
}

/// # Safety
/// A shader's code as the game hands it over.
unsafe fn code<'a>(b: &D3D12_SHADER_BYTECODE) -> &'a [u8] {
    if b.pShaderBytecode.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(b.pShaderBytecode.cast(), b.BytecodeLength) } }
}

/// The name that EldenQuality gives to the pipelines it has changed.
pub fn given_name(pipeline: usize) -> Option<String> {
    let raw = pipeline as *mut std::ffi::c_void;
    let mut size = 1024u32;
    let mut text = vec![0u16; 512];
    /// WKPDID_D3DDebugObjectNameW, which the windows crate leaves out here.
    const NAME: windows::core::GUID = windows::core::GUID::from_u128(0x4cca5fd8_921f_42c8_8566_70caf2a9b741);
    // SAFETY: a pipeline that is in use, and room for the name.
    unsafe {
        let pipeline = ID3D12PipelineState::from_raw_borrowed(&raw)?;
        pipeline.GetPrivateData(&NAME, &mut size, Some(text.as_mut_ptr().cast())).ok()?;
    }
    text.truncate(size as usize / 2);
    Some(String::from_utf16_lossy(&text).trim_end_matches('\0').to_owned())
}

unsafe extern "system" fn create_graphics(this: usize, desc: *const D3D12_GRAPHICS_PIPELINE_STATE_DESC, riid: usize, out: *mut usize) -> i32 {
    let r = original!(0, (usize, *const D3D12_GRAPHICS_PIPELINE_STATE_DESC, usize, *mut usize) -> i32, (this, desc, riid, out));
    if r >= 0 && !out.is_null() {
        // SAFETY: the game's description, and the pipeline that was made of it.
        unsafe {
            let (vs, ps) = (code(&(*desc).VS), code(&(*desc).PS));
            let name = match (shader::name(vs), shader::name(ps)) {
                (v, Some(p)) => format!("{p} [{}]", v.unwrap_or_default()),
                (Some(v), None) => format!("{v} (no pixel shader)"),
                _ => "unnamed".into(),
            };
            let p = Pipeline {
                name,
                vertex: Registers::read(vs).unwrap_or_default(),
                pixel: Registers::read(ps).unwrap_or_default(),
            };
            world().pipelines.insert(*out, p);
            inflight::made(*out);
        }
    }
    r
}

unsafe extern "system" fn create_compute(this: usize, desc: *const D3D12_COMPUTE_PIPELINE_STATE_DESC, riid: usize, out: *mut usize) -> i32 {
    let r = original!(1, (usize, *const D3D12_COMPUTE_PIPELINE_STATE_DESC, usize, *mut usize) -> i32, (this, desc, riid, out));
    if r >= 0 && !out.is_null() {
        // SAFETY: as above.
        unsafe {
            let cs = code(&(*desc).CS);
            let p = Pipeline {
                // Own shaders have no names. Their size tells which one it is.
                name: shader::name(cs).unwrap_or_else(|| format!("own{}", cs.len())),
                vertex: Registers::read(cs).unwrap_or_default(),
                pixel: Registers::default(),
            };
            world().pipelines.insert(*out, p);
            inflight::made(*out);
        }
    }
    r
}

/// For a trial: shaders whose name contains the text in `ELDEN_NOHOLES` get no pixel shader.
unsafe fn without_holes(desc: *const D3D12_PIPELINE_STATE_STREAM_DESC) -> Option<Vec<u64>> {
    static WANTED: LazyLock<Option<String>> = LazyLock::new(|| std::env::var("ELDEN_NOHOLES").ok());
    let wanted = WANTED.as_ref()?;
    // SAFETY: as the caller promises.
    unsafe {
        let data = std::slice::from_raw_parts((*desc).pPipelineStateSubobjectStream.cast::<u8>(), (*desc).SizeInBytes);
        let (_, at) = shader::stream(data).into_iter().find(|(kind, _)| *kind == 2)?;
        let ps = data.as_ptr().add(at).cast::<D3D12_SHADER_BYTECODE>().read_unaligned();
        shader::name(code(&ps)).filter(|n| n.contains(wanted.as_str()))?;
        let mut copy = vec![0u64; data.len().div_ceil(8)];
        let bytes = copy.as_mut_ptr().cast::<u8>();
        std::ptr::copy_nonoverlapping(data.as_ptr(), bytes, data.len());
        bytes.add(at).write_bytes(0, 16);
        Some(copy)
    }
}

unsafe extern "system" fn create_stream(this: usize, desc: *const D3D12_PIPELINE_STATE_STREAM_DESC, riid: usize, out: *mut usize) -> i32 {
    // SAFETY: the game's description.
    let changed = unsafe { without_holes(desc) };
    let new = changed.as_ref().map(|data| D3D12_PIPELINE_STATE_STREAM_DESC {
        // SAFETY: as above.
        SizeInBytes: unsafe { (*desc).SizeInBytes },
        pPipelineStateSubobjectStream: data.as_ptr() as *mut c_void,
    });
    let desc = new.as_ref().map_or(desc, std::ptr::from_ref);
    let r = original!(2, (usize, *const D3D12_PIPELINE_STATE_STREAM_DESC, usize, *mut usize) -> i32, (this, desc, riid, out));
    if r >= 0 && !out.is_null() {
        // SAFETY: the game's description; the parser stays inside of it.
        unsafe {
            let base = (*desc).pPipelineStateSubobjectStream.cast::<u8>();
            let data = std::slice::from_raw_parts(base, (*desc).SizeInBytes);
            let mut found: [&[u8]; 7] = [&[]; 7];
            for (kind, at) in shader::stream(data) {
                if let (1..=6, Some(slot)) = (kind, found.get_mut(kind as usize)) {
                    *slot = code(&base.add(at).cast::<D3D12_SHADER_BYTECODE>().read_unaligned());
                }
            }
            let [_, vs, ps, .., cs] = found;
            if dumps() {
                let mut line = format!("{:x} VS {} PS {} CS {}", *out, dump(vs), dump(ps), dump(cs));
                for (i, name) in [(3, "DS"), (4, "HS"), (5, "GS")] {
                    if !found[i].is_empty() {
                        let _ = write!(line, " {name} {}", dump(found[i]));
                    }
                }
                for (kind, at) in shader::stream(data) {
                    let words = |n: usize| (0..n).map(|i| base.add(at + i * 4).cast::<u32>().read_unaligned()).collect::<Vec<_>>();
                    let _ = match kind {
                        0 => write!(line, " root {:x}", base.add(at).cast::<usize>().read_unaligned()),
                        8 => write!(line, " blend {:?}", words(14)),
                        10 | 27 => write!(line, " raster {:?}", words(6)),
                        11 | 21 => write!(line, " depth {:?}", words(5)),
                        15 => write!(line, " targets {:?}", words(9)),
                        1 | 2 | 6 | 12 => Ok(()),
                        k => write!(line, " p{k}"),
                    };
                }
                note(&line);
            }
            let name = match (shader::name(vs), shader::name(ps), shader::name(cs)) {
                (_, _, Some(c)) => c,
                (v, Some(p), _) => format!("{p} [{}]", v.unwrap_or_default()),
                (Some(v), None, _) => format!("{v} (no pixel shader)"),
                _ => "unnamed".into(),
            };
            let first = if cs.is_empty() { vs } else { cs };
            let p = Pipeline { name, vertex: Registers::read(first).unwrap_or_default(), pixel: Registers::read(ps).unwrap_or_default() };
            world().pipelines.insert(*out, p);
            inflight::made(*out);
        }
    }
    r
}

unsafe extern "system" fn create_heap(this: usize, desc: *const D3D12_DESCRIPTOR_HEAP_DESC, riid: usize, out: *mut *mut c_void) -> i32 {
    let r = original!(3, (usize, *const D3D12_DESCRIPTOR_HEAP_DESC, usize, *mut *mut c_void) -> i32, (this, desc, riid, out));
    if r >= 0 && !out.is_null() {
        // SAFETY: as above.
        unsafe {
            let Some(heap) = ID3D12DescriptorHeap::from_raw_borrowed(&*out) else { return r };
            let visible = (*desc).Flags.contains(D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE);
            let gpu = if visible && (*desc).Type.0 == 0 { heap.GetGPUDescriptorHandleForHeapStart().ptr } else { 0 };
            if visible {
                log!("capture: visible heap {:x} of kind {} with {} places at {gpu:x}", heap.as_raw() as usize, (*desc).Type.0, (*desc).NumDescriptors);
            }
            let mut slots = vec![Descriptor::default(); (*desc).NumDescriptors as usize + 1];
            if let Some(last) = slots.last_mut() {
                last.size = (*desc).Type.0 as u32;
            }
            let mut w = world();
            // One that was in the same place is gone.
            let end = gpu + slots.len() as u64 * INCREMENTS[0].load(Relaxed) as u64;
            w.heaps.retain(|_, h| h.gpu == 0 || gpu == 0 || h.gpu >= end || h.gpu + h.slots.len() as u64 * INCREMENTS[0].load(Relaxed) as u64 <= gpu);
            w.heaps.insert(heap.GetCPUDescriptorHandleForHeapStart().ptr, Heap { gpu, slots });
        }
    }
    r
}

unsafe extern "system" fn create_root(this: usize, node: u32, data: *const u8, size: usize, riid: usize, out: *mut usize) -> i32 {
    let r = original!(4, (usize, u32, *const u8, usize, usize, *mut usize) -> i32, (this, node, data, size, riid, out));
    if r >= 0 && !out.is_null() {
        // SAFETY: as above.
        if dumps() {
            let code = unsafe { std::slice::from_raw_parts(data, size) };
            let _ = std::fs::write(crate::io::folder().join(format!("shaders/root-{:x}.bin", unsafe { *out })), code);
        }
        if let Some(root) = RootSignature::read(unsafe { std::slice::from_raw_parts(data, size) }) {
            world().roots.insert(unsafe { *out }, root);
        }
    }
    r
}

/// With `ELDEN_WATCH` the constants of every frame are looked through for numbers that are none: what comes out when code
/// divides by zero or uses memory that nobody has filled. A shader that counts with them may never end.
pub mod watch {
    use super::*;

    static ON: LazyLock<bool> = LazyLock::new(|| std::env::var_os("ELDEN_WATCH").is_some());
    /// The blocks of constants of this frame: address, size, and the thread that made them.
    static MADE: Mutex<Vec<(u64, u32)>> = Mutex::new(Vec::new());
    /// Endless, minus endless, and the two kinds of "not a number" that the processor makes.
    const NONE: [u32; 4] = [0x7F80_0000, 0xFF80_0000, 0xFFC0_0000, 0x7FC0_0000];

    #[derive(Default)]
    struct Found {
        count: u32,
        frames: [u32; 2],
        around: Vec<u32>,
    }
    /// By size of the block, place in it, and kind of number.
    static FOUND: LazyLock<Mutex<BTreeMap<(u32, u32, u32), Found>>> = LazyLock::new(Default::default);
    static LOOKED: AtomicU32 = AtomicU32::new(0);
    static FRAME: AtomicU32 = AtomicU32::new(0);

    pub fn made(address: u64, size: u32) {
        if *ON {
            MADE.lock().unwrap_or_else(|e| e.into_inner()).push((address, size));
        }
    }

    /// At the end of a frame, when everything is filled and still in place.
    pub fn frame() {
        if !*ON {
            return;
        }
        let frame = FRAME.fetch_add(1, Relaxed);
        let made = std::mem::take(&mut *MADE.lock().unwrap_or_else(|e| e.into_inner()));
        let blocks: Vec<(usize, u32)> = {
            let w = world();
            made.iter().filter_map(|(address, size)| w.buffer(*address).filter(|(b, _)| b.cpu != 0).map(|(b, at)| (b.cpu + at as usize, *size))).collect()
        };
        LOOKED.fetch_add(blocks.len() as u32, Relaxed);
        for (at, size) in blocks {
            // SAFETY: a mapped upload buffer that is still alive, and a view inside of it.
            let words = unsafe { std::slice::from_raw_parts(at as *const u32, size as usize / 4) };
            for (i, word) in words.iter().enumerate().filter(|(_, w)| NONE.contains(w)) {
                let mut found = FOUND.lock().unwrap_or_else(|e| e.into_inner());
                let f = found.entry((size, i as u32 * 4, *word)).or_default();
                if f.count == 0 {
                    f.frames[0] = frame;
                    f.around = words[i.saturating_sub(4)..(i + 5).min(words.len())].to_vec();
                }
                f.count += 1;
                f.frames[1] = frame;
            }
        }
    }

    pub fn report() -> String {
        let mut out = format!("frame {}, {} blocks of constants looked at", FRAME.load(Relaxed), LOOKED.load(Relaxed));
        for ((size, place, kind), f) in FOUND.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            let around: Vec<String> = f.around.iter().map(|w| format!("{:.4}", f32::from_bits(*w))).collect();
            let _ = write!(out, "\n  block of {size} at {place}: {kind:x}, {} times in frames {}-{}: {}", f.count, f.frames[0], f.frames[1], around.join(" "));
        }
        out
    }
}

fn put(handle: usize, d: Descriptor) {
    if let Some(slot) = world().slot(handle) {
        *slot = Descriptor { written: inflight::clock(), ..d };
    }
}

unsafe extern "system" fn create_cbv(this: usize, desc: *const D3D12_CONSTANT_BUFFER_VIEW_DESC, handle: usize) {
    if !desc.is_null() {
        // SAFETY: the game's description.
        let d = unsafe { *desc };
        watch::made(d.BufferLocation, d.SizeInBytes);
        put(handle, Descriptor { kind: b'b', what: d.BufferLocation, size: d.SizeInBytes, format: 0, written: 0 });
    }
    original!(5, (usize, *const D3D12_CONSTANT_BUFFER_VIEW_DESC, usize) -> (), (this, desc, handle))
}

unsafe extern "system" fn create_srv(this: usize, resource: usize, desc: *const D3D12_SHADER_RESOURCE_VIEW_DESC, handle: usize) {
    // SAFETY: as above. The scene for rays has an address in place of a resource.
    let (format, scene) = if desc.is_null() {
        (0, None)
    } else {
        unsafe {
            let is_scene = (*desc).ViewDimension == D3D12_SRV_DIMENSION_RAYTRACING_ACCELERATION_STRUCTURE;
            ((*desc).Format.0 as u32, is_scene.then(|| (*desc).Anonymous.RaytracingAccelerationStructure.Location))
        }
    };
    inflight::born(resource);
    let view = scene.map(|at| Descriptor { kind: b'a', what: at, size: 0, format, written: 0 });
    put(handle, view.unwrap_or(Descriptor { kind: b't', what: resource as u64, size: 0, format, written: 0 }));
    original!(6, (usize, usize, *const D3D12_SHADER_RESOURCE_VIEW_DESC, usize) -> (), (this, resource, desc, handle))
}

unsafe extern "system" fn create_uav(this: usize, resource: usize, counter: usize, desc: *const D3D12_UNORDERED_ACCESS_VIEW_DESC, handle: usize) {
    // SAFETY: as above.
    let format = if desc.is_null() { 0 } else { unsafe { (*desc).Format.0 as u32 } };
    inflight::born(resource);
    put(handle, Descriptor { kind: b'u', what: resource as u64, size: 0, format, written: 0 });
    original!(7, (usize, usize, usize, *const D3D12_UNORDERED_ACCESS_VIEW_DESC, usize) -> (), (this, resource, counter, desc, handle))
}

unsafe extern "system" fn create_rtv(this: usize, resource: usize, desc: *const D3D12_RENDER_TARGET_VIEW_DESC, handle: usize) {
    // SAFETY: as above.
    let format = if desc.is_null() { 0 } else { unsafe { (*desc).Format.0 as u32 } };
    inflight::born(resource);
    put(handle, Descriptor { kind: b'r', what: resource as u64, size: 0, format, written: 0 });
    original!(8, (usize, usize, *const D3D12_RENDER_TARGET_VIEW_DESC, usize) -> (), (this, resource, desc, handle))
}

unsafe extern "system" fn create_dsv(this: usize, resource: usize, desc: *const D3D12_DEPTH_STENCIL_VIEW_DESC, handle: usize) {
    // SAFETY: as above.
    let (format, flags) = if desc.is_null() { (0, 0) } else { unsafe { ((*desc).Format.0 as u32, (*desc).Flags.0 as u32) } };
    inflight::born(resource);
    put(handle, Descriptor { kind: b'd', what: resource as u64, size: flags, format, written: 0 });
    original!(9, (usize, usize, *const D3D12_DEPTH_STENCIL_VIEW_DESC, usize) -> (), (this, resource, desc, handle))
}

fn copy(to: usize, from: usize, count: usize, kind: usize) {
    trail(|| format!("CopyDescriptorsSimple {count} kind {kind} to {to:x} from {from:x}"));
    let step = INCREMENTS[kind & 3].load(Relaxed);
    let mut w = world();
    for i in 0..count {
        let d = w.slot(from + i * step).map(|d| *d).unwrap_or_default();
        if let Some(slot) = w.slot(to + i * step) {
            *slot = d;
        }
    }
}

#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn copy_descriptors(
    this: usize,
    to_count: u32,
    to: *const usize,
    to_sizes: *const u32,
    from_count: u32,
    from: *const usize,
    from_sizes: *const u32,
    kind: u32,
) {
    // SAFETY: the game's arrays; missing sizes mean one each.
    unsafe {
        let size = |sizes: *const u32, i: usize| if sizes.is_null() { 1 } else { sizes.add(i).read() as usize };
        let step = INCREMENTS[kind as usize & 3].load(Relaxed);
        let sources: Vec<usize> =
            (0..from_count as usize).flat_map(|i| (0..size(from_sizes, i)).map(move |j| from.add(i).read() + j * step)).collect();
        let targets = (0..to_count as usize).flat_map(|i| (0..size(to_sizes, i)).map(move |j| to.add(i).read() + j * step));
        trail(|| format!("CopyDescriptors {to_count}/{from_count} kind {kind}, {} in all", sources.len()));
        let mut w = world();
        for (t, s) in targets.zip(sources) {
            let d = w.slot(s).map(|d| *d).unwrap_or_default();
            if let Some(slot) = w.slot(t) {
                *slot = d;
            }
        }
    }
    original!(10, (usize, u32, *const usize, *const u32, u32, *const usize, *const u32, u32) -> (), (this, to_count, to, to_sizes, from_count, from, from_sizes, kind))
}

unsafe extern "system" fn copy_descriptors_simple(this: usize, count: u32, to: usize, from: usize, kind: u32) {
    copy(to, from, count as usize, kind as usize);
    original!(11, (usize, u32, usize, usize, u32) -> (), (this, count, to, from, kind))
}

fn remember(result: i32, out: *mut *mut c_void, upload: bool) {
    if result < 0 || out.is_null() {
        return;
    }
    // SAFETY: the resource that was just made.
    unsafe {
        let Some(r) = ID3D12Resource::from_raw_borrowed(&*out) else { return };
        let d = r.GetDesc();
        let pointer = r.as_raw() as usize;
        let mut w = world();
        let text = if d.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
            let mut cpu = std::ptr::null_mut();
            let mapped = upload && r.Map(0, None, Some(&mut cpu)).is_ok();
            let buffer = Resource { pointer, size: d.Width, upload, cpu: if mapped { cpu as usize } else { 0 } };
            w.buffers.insert(r.GetGPUVirtualAddress(), buffer);
            format!("buffer {}{}", d.Width, if upload { " upload" } else { "" })
        } else {
            let extra = format!("{}{}", if d.DepthOrArraySize > 1 { format!("x{}", d.DepthOrArraySize) } else { String::new() }, if d.MipLevels > 1 { format!("m{}", d.MipLevels) } else { String::new() });
            format!("{}x{}{extra} f{} F{:x}", d.Width, d.Height, d.Format.0, d.Flags.0)
        };
        let id = w.resources.len() as u32;
        let id = w.resources.get(&pointer).map_or(id, |r| r.0);
        w.resources.insert(pointer, (id, text));
    }
}

#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn create_committed(this: usize, heap: *const D3D12_HEAP_PROPERTIES, flags: u32, desc: usize, state: u32, clear: usize, riid: usize, out: *mut *mut c_void) -> i32 {
    let r = original!(12, (usize, *const D3D12_HEAP_PROPERTIES, u32, usize, u32, usize, usize, *mut *mut c_void) -> i32, (this, heap, flags, desc, state, clear, riid, out));
    // SAFETY: the game's description.
    remember(r, out, unsafe { (*heap).Type } == D3D12_HEAP_TYPE_UPLOAD || unsafe { (*heap).CPUPageProperty } == D3D12_CPU_PAGE_PROPERTY_WRITE_COMBINE);
    r
}

#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn create_committed1(this: usize, heap: *const D3D12_HEAP_PROPERTIES, flags: u32, desc: usize, state: u32, clear: usize, session: usize, riid: usize, out: *mut *mut c_void) -> i32 {
    let r = original!(14, (usize, *const D3D12_HEAP_PROPERTIES, u32, usize, u32, usize, usize, usize, *mut *mut c_void) -> i32, (this, heap, flags, desc, state, clear, session, riid, out));
    // SAFETY: as above.
    remember(r, out, unsafe { (*heap).Type } == D3D12_HEAP_TYPE_UPLOAD);
    r
}

unsafe extern "system" fn create_placed(this: usize, heap: *mut c_void, offset: u64, desc: usize, state: u32, clear: usize, riid: usize, out: *mut *mut c_void) -> i32 {
    let r = original!(13, (usize, *mut c_void, u64, usize, u32, usize, usize, *mut *mut c_void) -> i32, (this, heap, offset, desc, state, clear, riid, out));
    // SAFETY: the game's heap.
    let upload = unsafe { ID3D12Heap::from_raw_borrowed(&heap).is_some_and(|h| h.GetDesc().Properties.Type == D3D12_HEAP_TYPE_UPLOAD) };
    remember(r, out, upload);
    r
}

unsafe extern "system" fn reset(this: usize, allocator: usize, pipeline: usize) -> i32 {
    inflight::begin(this, pipeline);
    if active() {
        world().lists.insert(this, List { pipeline, ..Default::default() });
    }
    original!(15, (usize, usize, usize) -> i32, (this, allocator, pipeline))
}

unsafe extern "system" fn close(this: usize) -> i32 {
    if active() {
        world().mark(this, "");
    }
    original!(43, (usize) -> i32, (this))
}

unsafe extern "system" fn draw(this: usize, vertices: u32, instances: u32, a: u32, b: u32) {
    inflight::drawn(this, false);
    inflight::draws(this, a, vertices);
    if active() {
        world().drawn(this, format!("draw {vertices}x{instances}"), false);
    }
    original!(16, (usize, u32, u32, u32, u32) -> (), (this, vertices, instances, a, b))
}

unsafe extern "system" fn draw_indexed(this: usize, indices: u32, instances: u32, a: u32, b: i32, c: u32) {
    inflight::drawn(this, false);
    inflight::draws_indexed(this, a, indices, b);
    if active() {
        world().drawn(this, format!("draw i{indices}x{instances}"), false);
    }
    original!(17, (usize, u32, u32, u32, i32, u32) -> (), (this, indices, instances, a, b, c))
}

unsafe extern "system" fn dispatch(this: usize, x: u32, y: u32, z: u32) {
    inflight::drawn(this, true);
    if active() {
        world().drawn(this, format!("dispatch {x}x{y}x{z}"), true);
    }
    original!(18, (usize, u32, u32, u32) -> (), (this, x, y, z))
}

unsafe extern "system" fn rays(this: usize, desc: *const D3D12_DISPATCH_RAYS_DESC) {
    if active() {
        // SAFETY: the game's description.
        let d = unsafe { &*desc };
        let mut w = world();
        let mut text = format!(
            "RAYS {}x{}x{} raygen {}b miss {}b/{} hit {}b/{}",
            d.Width, d.Height, d.Depth, d.RayGenerationShaderRecord.SizeInBytes, d.MissShaderTable.SizeInBytes, d.MissShaderTable.StrideInBytes,
            d.HitGroupTable.SizeInBytes, d.HitGroupTable.StrideInBytes,
        );
        let mut constants = Vec::new();
        if let Some(l) = w.lists.get(&this) {
            let _ = write!(text, " state {:x} root {:x}", l.pipeline, l.roots[1]);
            let mut arguments: Vec<_> = l.arguments[1].iter().map(|(k, v)| (*k, *v)).collect();
            arguments.sort();
            for (parameter, value) in arguments {
                let _ = write!(text, "\n      parameter {parameter}: {}", w.contents(value, &format!("p{parameter}"), &mut constants));
            }
        }
        let records = [
            ("raygen", d.RayGenerationShaderRecord.StartAddress, d.RayGenerationShaderRecord.SizeInBytes),
            ("miss 0", d.MissShaderTable.StartAddress, d.MissShaderTable.StrideInBytes),
            ("miss 1", d.MissShaderTable.StartAddress + d.MissShaderTable.StrideInBytes, d.MissShaderTable.StrideInBytes),
            ("hit 0", d.HitGroupTable.StartAddress, d.HitGroupTable.StrideInBytes),
            ("hit 1", d.HitGroupTable.StartAddress + d.HitGroupTable.StrideInBytes, d.HitGroupTable.StrideInBytes),
        ];
        for (name, address, size) in records {
            let Some(bytes) = w.read(address, size as usize) else {
                let _ = write!(text, "\n      {name}: can't be read");
                continue;
            };
            let words: Vec<u64> = bytes.chunks_exact(8).map(|b| u64::from_le_bytes(b.try_into().unwrap())).collect();
            let _ = write!(text, "\n      {name}: id {:016x}{:016x}{:016x}{:016x}", words[0], words[1], words[2], words[3]);
            for (k, value) in words[4..].iter().enumerate() {
                let _ = write!(text, "\n        local {k}: {}", w.contents(*value, &format!("{name}.{k}"), &mut constants));
            }
        }
        // Every record in a file of its own: who, and the textures.
        let mut table = String::new();
        let stride = d.HitGroupTable.StrideInBytes.max(1);
        for k in 0..d.HitGroupTable.SizeInBytes / stride {
            let Some(bytes) = w.read(d.HitGroupTable.StartAddress + k * stride, stride as usize) else { break };
            let words: Vec<u64> = bytes.chunks_exact(8).map(|b| u64::from_le_bytes(b.try_into().unwrap())).collect();
            let _ = write!(table, "{k}: {:016x}{:016x} {:x?}", words[0], words[1], &words[4..]);
            for i in 0..12 {
                match w.at_gpu(words[6], i) {
                    Some(d) if d.kind == b't' => _ = write!(table, " t{i}={}", w.descriptor(d)),
                    Some(d) => _ = write!(table, " t{i}={}", if d.kind == 0 { '-' } else { d.kind as char }),
                    None => break,
                }
            }
            table.push('\n');
        }
        let _ = std::fs::write(crate::io::folder().join("rt-table.txt"), table);
        w.event(this, text, constants);
    }
    original!(34, (usize, *const D3D12_DISPATCH_RAYS_DESC) -> (), (this, desc))
}

/// What each acceleration structure was made from, by its address.
static SHAPES: LazyLock<Mutex<HashMap<u64, String>>> = LazyLock::new(Default::default);

/// The parts of a structure in words: triangles, the way corners are stored, and how often it was built or refitted.
///
/// # Safety
/// `inputs` describes a structure of geometry.
unsafe fn shape(inputs: &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS) -> String {
    let mut text = format!("flags {:x} parts {}", inputs.Flags.0, inputs.NumDescs);
    for k in 0..inputs.NumDescs as usize {
        // SAFETY: as promised by the caller.
        let part = unsafe {
            if inputs.DescsLayout == D3D12_ELEMENTS_LAYOUT_ARRAY { &*inputs.Anonymous.pGeometryDescs.add(k) } else { &**inputs.Anonymous.ppGeometryDescs.add(k) }
        };
        if part.Type != D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES {
            text += " | boxes";
            continue;
        }
        // SAFETY: the type says so.
        let t = unsafe { &part.Anonymous.Triangles };
        let _ = write!(
            text,
            " | {} triangles, {} corners f{} every {}, indices f{}, flags {}{}",
            if t.IndexCount > 0 { t.IndexCount } else { t.VertexCount } / 3,
            t.VertexCount,
            t.VertexFormat.0,
            t.VertexBuffer.StrideInBytes,
            t.IndexFormat.0,
            part.Flags.0,
            if t.Transform3x4 != 0 { ", moved" } else { "" },
        );
    }
    text
}

unsafe extern "system" fn build(this: usize, desc: *const D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC, count: u32, infos: usize) {
    // SAFETY: the game's description.
    let (d, i) = unsafe { (&*desc, &(*desc).Inputs) };
    let scene = i.Type == D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL;
    let update = i.Flags.0 & D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE.0 != 0;
    if !scene && !update {
        // SAFETY: as above.
        let text = unsafe { shape(i) };
        SHAPES.lock().unwrap_or_else(|e| e.into_inner()).insert(d.DestAccelerationStructureData, text);
    }
    if active() {
        let what = if update { "refit" } else { "build" };
        let mut w = world();
        if scene {
            w.event(this, format!("AS {what} scene of {} flags {:x} at {:x}", i.NumDescs, i.Flags.0, d.DestAccelerationStructureData), Vec::new());
            // SAFETY: the kind of the structure says which of the addresses it is.
            let address = unsafe { i.Anonymous.InstanceDescs };
            if let Some(bytes) = w.read(address, i.NumDescs as usize * 64) {
                write_scene(&bytes);
            }
        } else {
            // SAFETY: as above.
            let text = unsafe { shape(i) };
            w.event(this, format!("AS {what} geometry flags {:x} at {:x} {text}", i.Flags.0, d.DestAccelerationStructureData), Vec::new());
        }
    }
    original!(40, (usize, *const D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC, u32, usize) -> (), (this, desc, count, infos))
}

/// Everything in the ray tracing scene, one line each: place, size of the axes, masks and what it is made of.
fn write_scene(bytes: &[u8]) {
    let shapes = SHAPES.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = String::new();
    for b in bytes.chunks_exact(64) {
        let f = |k: usize| f32::from_le_bytes(b[k * 4..k * 4 + 4].try_into().unwrap());
        let u = |k: usize| u32::from_le_bytes(b[k * 4..k * 4 + 4].try_into().unwrap());
        let size = (0..3).map(|c| (f(c).powi(2) + f(c + 4).powi(2) + f(c + 8).powi(2)).sqrt()).fold(0.0, f32::max);
        let blas = u64::from_le_bytes(b[56..64].try_into().unwrap());
        let _ = writeln!(
            out,
            "{:.2} {:.2} {:.2} scale {size:.2} id {} mask {:x} hit {} flags {:x} blas {blas:x} {}",
            f(3), f(7), f(11), u(12) & 0xFF_FFFF, u(12) >> 24, u(13) & 0xFF_FFFF, u(13) >> 24,
            shapes.get(&blas).map_or("unknown", |s| s.as_str()),
        );
    }
    let _ = std::fs::write(crate::io::folder().join("rt-scene.txt"), out);
}

unsafe extern "system" fn set_state_object(this: usize, object: usize) {
    if active() {
        world().lists.entry(this).or_default().pipeline = object;
    }
    original!(41, (usize, usize) -> (), (this, object))
}

unsafe extern "system" fn create_state_object(this: usize, desc: *const D3D12_STATE_OBJECT_DESC, id: usize, out: *mut usize) -> i32 {
    crate::lazy::slow(20);
    let begun = std::time::Instant::now();
    let result = original!(42, (usize, *const D3D12_STATE_OBJECT_DESC, usize, *mut usize) -> i32, (this, desc, id, out));
    // SAFETY: the game's description, and its result.
    unsafe {
        let d = &*desc;
        let made = if result >= 0 && !out.is_null() { *out } else { 0 };
        let parts = std::slice::from_raw_parts(d.pSubobjects, d.NumSubobjects as usize);
        note(&format!("state object {made:x} type {} result {result:x} parts {} in {:.1} ms", d.Type.0, parts.len(), begun.elapsed().as_secs_f32() * 1000.0));
        for (index, part) in parts.iter().enumerate() {
            let text = match part.Type {
                D3D12_STATE_SUBOBJECT_TYPE_DXIL_LIBRARY => {
                    let l = &*part.pDesc.cast::<D3D12_DXIL_LIBRARY_DESC>();
                    let code = std::slice::from_raw_parts(l.DXILLibrary.pShaderBytecode.cast::<u8>(), l.DXILLibrary.BytecodeLength);
                    let exports = if l.NumExports == 0 { &[][..] } else { std::slice::from_raw_parts(l.pExports, l.NumExports as usize) };
                    let names: Vec<_> = exports.iter().map(|e| format!("{}={}", e.Name.display(), if e.ExportToRename.is_null() { "".into() } else { e.ExportToRename.to_string().unwrap_or_default() })).collect();
                    format!("library {} {names:?}", dump(code))
                }
                D3D12_STATE_SUBOBJECT_TYPE_HIT_GROUP => {
                    let h = &*part.pDesc.cast::<D3D12_HIT_GROUP_DESC>();
                    let name = |p: windows::core::PCWSTR| if p.is_null() { "-".to_owned() } else { p.to_string().unwrap_or_default() };
                    format!("hit group {} any {} closest {}", name(h.HitGroupExport), name(h.AnyHitShaderImport), name(h.ClosestHitShaderImport))
                }
                D3D12_STATE_SUBOBJECT_TYPE_RAYTRACING_SHADER_CONFIG => {
                    let c = &*part.pDesc.cast::<D3D12_RAYTRACING_SHADER_CONFIG>();
                    format!("shader config payload {} attributes {}", c.MaxPayloadSizeInBytes, c.MaxAttributeSizeInBytes)
                }
                D3D12_STATE_SUBOBJECT_TYPE_RAYTRACING_PIPELINE_CONFIG => {
                    format!("pipeline config depth {}", (*part.pDesc.cast::<D3D12_RAYTRACING_PIPELINE_CONFIG>()).MaxTraceRecursionDepth)
                }
                D3D12_STATE_SUBOBJECT_TYPE_GLOBAL_ROOT_SIGNATURE | D3D12_STATE_SUBOBJECT_TYPE_LOCAL_ROOT_SIGNATURE => {
                    let pointer = part.pDesc.cast::<usize>().read();
                    let known = world().roots.contains_key(&pointer);
                    format!("{} root signature {pointer:x} known {known}", if part.Type == D3D12_STATE_SUBOBJECT_TYPE_GLOBAL_ROOT_SIGNATURE { "global" } else { "local" })
                }
                D3D12_STATE_SUBOBJECT_TYPE_EXISTING_COLLECTION => format!("collection {:x}", part.pDesc.cast::<usize>().read()),
                D3D12_STATE_SUBOBJECT_TYPE_SUBOBJECT_TO_EXPORTS_ASSOCIATION => {
                    let a = &*part.pDesc.cast::<D3D12_SUBOBJECT_TO_EXPORTS_ASSOCIATION>();
                    let names: Vec<_> = (0..a.NumExports as usize).map(|k| (*a.pExports.add(k)).to_string().unwrap_or_default()).collect();
                    let to = a.pSubobjectToAssociate.offset_from(d.pSubobjects);
                    format!("association of part {to} to {names:?}")
                }
                other => format!("type {}", other.0),
            };
            note(&format!("  part {index}: {text}"));
        }
    }
    result
}

unsafe extern "system" fn indirect(this: usize, signature: usize, max: u32, arguments: usize, offset: u64, count: usize, count_offset: u64) {
    if active() {
        world().drawn(this, format!("indirect {max}"), false);
    }
    original!(33, (usize, usize, u32, usize, u64, usize, u64) -> (), (this, signature, max, arguments, offset, count, count_offset))
}

unsafe extern "system" fn copy_texture(this: usize, to: *const D3D12_TEXTURE_COPY_LOCATION, x: u32, y: u32, z: u32, from: *const D3D12_TEXTURE_COPY_LOCATION, area: usize) {
    if active() {
        let mut w = world();
        // SAFETY: the game's descriptions; the pointers are only used as numbers.
        let (t, f) = unsafe { ((*to).pResource.as_ref().map_or(0, |r| r.as_raw() as usize), (*from).pResource.as_ref().map_or(0, |r| r.as_raw() as usize)) };
        let text = format!("COPY {} <- {}", w.describe(t), w.describe(f));
        w.event(this, text, Vec::new());
    }
    original!(19, (usize, *const D3D12_TEXTURE_COPY_LOCATION, u32, u32, u32, *const D3D12_TEXTURE_COPY_LOCATION, usize) -> (), (this, to, x, y, z, from, area))
}

unsafe extern "system" fn copy_resource(this: usize, to: usize, from: usize) {
    if active() {
        let mut w = world();
        let text = format!("COPY {} <- {}", w.describe(to), w.describe(from));
        w.event(this, text, Vec::new());
    }
    original!(20, (usize, usize, usize) -> (), (this, to, from))
}

unsafe extern "system" fn viewports(this: usize, count: u32, list: *const D3D12_VIEWPORT) {
    trail(|| format!("RSSetViewports {count}"));
    if active() && count > 0 {
        // SAFETY: the game's array.
        let v = unsafe { *list };
        let mut w = world();
        w.lists.entry(this).or_default().view = format!("view {}x{}", v.Width, v.Height);
        if w.wanted == "VIEW" {
            let text = format!("{}VIEW {}x{} from {}", pass(), v.Width, v.Height, callers());
            w.event(this, text, Vec::new());
        }
    }
    original!(21, (usize, u32, *const D3D12_VIEWPORT) -> (), (this, count, list))
}

/// Only the part of a target that a lamp reaches is drawn: worth knowing where rectangles are wrong.
unsafe extern "system" fn scissors(this: usize, count: u32, list: *const windows::Win32::Foundation::RECT) {
    if active() && count > 0 {
        // SAFETY: the game's array.
        let r = unsafe { *list };
        if world().wanted == "SCISSOR" {
            let text = format!("SCISSOR {}..{} x {}..{}", r.left, r.right, r.top, r.bottom);
            world().event(this, text, Vec::new());
        }
    }
    original!(44, (usize, u32, *const windows::Win32::Foundation::RECT) -> (), (this, count, list))
}

unsafe extern "system" fn set_pipeline(this: usize, pipeline: usize) {
    inflight::pipeline(this, pipeline);
    trail(|| format!("SetPipelineState {}", world().pipelines.get(&pipeline).map_or("?", |p| &p.name)));
    if active() {
        world().lists.entry(this).or_default().pipeline = pipeline;
    }
    original!(22, (usize, usize) -> (), (this, pipeline))
}

unsafe extern "system" fn barrier(this: usize, count: u32, list: *const D3D12_RESOURCE_BARRIER) {
    trail(|| format!("ResourceBarrier {count}"));
    if active() {
        let mut w = world();
        // SAFETY: the game's array.
        for b in unsafe { std::slice::from_raw_parts(list, count as usize) } {
            if b.Type == D3D12_RESOURCE_BARRIER_TYPE_TRANSITION {
                // SAFETY: the kind says which one it is.
                let t = unsafe { &b.Anonymous.Transition };
                let pointer = t.pResource.as_ref().map_or(0, |r| r.as_raw() as usize);
                let text = format!("BARRIER {} {:x} -> {:x}", w.describe(pointer), t.StateBefore.0, t.StateAfter.0);
                w.event(this, text, Vec::new());
            }
        }
    }
    original!(23, (usize, u32, *const D3D12_RESOURCE_BARRIER) -> (), (this, count, list))
}

fn root(list: usize, side: usize, root: usize) {
    inflight::root(list, side, root);
    trail(|| format!("SetRootSignature side {side} {root:x}"));
    if active() {
        let mut w = world();
        let l = w.lists.entry(list).or_default();
        l.roots[side] = root;
        l.arguments[side].clear();
    }
}

fn argument(list: usize, side: usize, parameter: u32, value: u64) {
    inflight::argument(list, side, parameter, value);
    trail(|| format!("SetRootArgument side {side} [{parameter}] {value:x}"));
    if active() {
        world().lists.entry(list).or_default().arguments[side].insert(parameter, value);
    }
}

unsafe extern "system" fn compute_root(this: usize, r: usize) {
    root(this, 1, r);
    original!(24, (usize, usize) -> (), (this, r))
}

unsafe extern "system" fn graphics_root(this: usize, r: usize) {
    root(this, 0, r);
    original!(25, (usize, usize) -> (), (this, r))
}

macro_rules! arguments {
    ($($name:ident $slot:literal $side:literal),*) => { $(
        unsafe extern "system" fn $name(this: usize, parameter: u32, value: u64) {
            argument(this, $side, parameter, value);
            original!($slot, (usize, u32, u64) -> (), (this, parameter, value))
        }
    )* };
}
arguments!(
    compute_table 26 1, graphics_table 27 0, compute_cbv 28 1, graphics_cbv 29 0,
    compute_srv 36 1, graphics_srv 37 0, compute_uav 38 1, graphics_uav 39 0
);

unsafe extern "system" fn heaps(this: usize, count: u32, list: usize) {
    trail(|| format!("SetDescriptorHeaps {count}"));
    if active() {
        // SAFETY: the game's array.
        let heaps: Vec<String> = unsafe { std::slice::from_raw_parts(list as *const usize, count as usize) }.iter().map(|h| format!("{h:x}")).collect();
        world().event(this, format!("HEAPS {}", heaps.join(" ")), Vec::new());
    }
    original!(35, (usize, u32, usize) -> (), (this, count, list))
}

unsafe extern "system" fn targets(this: usize, count: u32, list: *const usize, single: i32, depth: *const usize) {
    trail(|| format!("OMSetRenderTargets {count} single {single} depth {}", !depth.is_null()));
    if active() {
        let mut w = world();
        let mut text = String::from("rt=[");
        for i in 0..count as usize {
            // SAFETY: the game's array: one handle for a row of them, or one each.
            let handle = unsafe { if single != 0 { *list + i * INCREMENTS[2].load(Relaxed) } else { *list.add(i) } };
            let d = w.slot(handle).map(|d| *d).unwrap_or_default();
            text += &w.descriptor(d);
            text.push(' ');
        }
        text.push(']');
        if !depth.is_null() {
            // SAFETY: as above.
            let d = w.slot(unsafe { *depth }).map(|d| *d).unwrap_or_default();
            let _ = write!(text, " ds={}{}", w.descriptor(d), if d.size != 0 { " read-only" } else { "" });
        }
        w.lists.entry(this).or_default().targets = text;
    }
    original!(30, (usize, u32, *const usize, i32, *const usize) -> (), (this, count, list, single, depth))
}

unsafe extern "system" fn clear_depth(this: usize, handle: usize, flags: u32, depth: f32, stencil: u8, count: u32, areas: usize) {
    if active() {
        let mut w = world();
        let d = w.slot(handle).map(|d| *d).unwrap_or_default();
        let text = format!("CLEAR {} {depth}", w.descriptor(d));
        w.event(this, text, Vec::new());
    }
    original!(31, (usize, usize, u32, f32, u8, u32, usize) -> (), (this, handle, flags, depth, stencil, count, areas))
}

unsafe extern "system" fn clear_target(this: usize, handle: usize, color: *const [f32; 4], count: u32, areas: usize) {
    if active() {
        let mut w = world();
        let d = w.slot(handle).map(|d| *d).unwrap_or_default();
        // SAFETY: the game's colour.
        let text = format!("CLEAR {} {:?}", w.descriptor(d), unsafe { *color });
        w.event(this, text, Vec::new());
    }
    original!(32, (usize, usize, *const [f32; 4], u32, usize) -> (), (this, handle, color, count, areas))
}

thread_local! {
    /// What the engine carries out on this thread: its state while it goes through the commands of its passes.
    static CONTEXT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
static EXECUTE: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn on_execute(commands: usize, context: usize, first: u32, end: u32, which: u32) {
    let before = CONTEXT.replace(context);
    if active() {
        let read = |at: usize| elden_common::memory::read::<u32>(at).unwrap_or(0);
        let entries = elden_common::memory::read::<usize>(commands + 8).unwrap_or(0);
        let step = |i: u32| read(entries + i as usize * 0x18) >> 16;
        let camera = elden_common::memory::read::<usize>(context + 0x448).unwrap_or(0);
        if step(first) >> 7 & 0x3f >= 0x35 {
            elden_common::log!(
                "execute {first}..{end} of {} which {which}: {:02x}.{:02x} to {:02x}.{:02x}, context {context:x} mode {} camera {:+x} {}x{} -> {}x{} flags {:x}",
                read(commands + 0x10), step(first) >> 7 & 0x3f, step(first) & 0x7f, step(end.wrapping_sub(1)) >> 7 & 0x3f, step(end.wrapping_sub(1)) & 0x7f,
                read(context + 0x79c), camera as isize - context as isize, read(camera + 0xa0), read(camera + 0xa4), read(camera + 0xa8), read(camera + 0xac),
                read(context + 0x7a0),
            );
        }
    }
    // SAFETY: the original with its own arguments.
    unsafe {
        let original: unsafe extern "system" fn(usize, usize, u32, u32, u32) = std::mem::transmute(EXECUTE.load(Relaxed));
        original(commands, context, first, end, which);
    }
    CONTEXT.set(before);
}

/// Where the engine is: group and step, which resolution the step is drawn at, and the context itself.
fn pass() -> String {
    let at = CONTEXT.get();
    if at == 0 {
        return String::new();
    }
    let word = |offset: usize| elden_common::memory::read::<u32>(at + offset).unwrap_or(0);
    format!("<{:02x}.{:02x} m{} {:x}> ", word(0x114), word(0x118), word(0x79c), at & 0xffffff)
}

/// The same as a number: the group in the upper byte, the step in the lower one.
pub fn pass_number() -> u32 {
    let at = CONTEXT.get();
    if at == 0 {
        return u32::MAX;
    }
    let word = |offset: usize| elden_common::memory::read::<u32>(at + offset).unwrap_or(0);
    word(0x114) << 8 | word(0x118) & 0xFF
}

pub fn follow_engine() {
    let target = elden_common::module::game().base + 0x1b3f480;
    // SAFETY: the function that goes through the commands, in the one version of the game that the rig runs.
    if let Err(e) = unsafe { elden_common::hook::function_into(target, on_execute as *const () as usize, &EXECUTE) } {
        elden_common::log!("passes: {e}");
    }
}

/// The places in the game that led here, innermost first.
fn callers() -> String {
    let mut frames = [std::ptr::null_mut(); 24];
    // SAFETY: room for as many frames as it is told.
    let count = unsafe { RtlCaptureStackBackTrace(0, &mut frames, None) } as usize;
    let places = frames[..count].iter().map(|f| crate::crash::place(*f as usize));
    places.filter_map(|p| p.strip_prefix("eldenring.exe+").map(str::to_owned)).collect::<Vec<_>>().join(" ")
}
