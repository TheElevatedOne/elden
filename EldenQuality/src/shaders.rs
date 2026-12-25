//! Changes the shaders of plants, flags, birds, waterfalls, characters and everything else that moves, so that they also say
//! how far each pixel moved (see the crate `elden-motion`). That happens on a thread of its own while the game loads, so the
//! game never waits for it, and the results are kept for the next start.
use std::{
    collections::HashMap,
    ffi::c_void,
    fs,
    io::Write as _,
    mem::ManuallyDrop,
    sync::{
        Arc, LazyLock, Mutex, MutexGuard,
        atomic::{AtomicU32, Ordering::Relaxed},
        mpsc::{Receiver, Sender, channel},
    },
};

use elden_common::{log, module, shader, shader::part};
use windows::{
    Win32::{
        Graphics::{Direct3D12::*, Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT},
        System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL},
    },
    core::{Interface, PCSTR},
};

use crate::{
    compiler::Compiler,
    motion,
    passes::{self, Other},
    textures,
};

/// How many pipelines have been changed.
pub static CHANGED: AtomicU32 = AtomicU32::new(0);

/// Parts of a pipeline that stand in the way: other kinds of shaders.
const OTHER_SHADERS: std::ops::RangeInclusive<u32> = 3..=6;
const BLEND: u32 = 8;
const INPUTS: u32 = 12;
const READY_MADE: u32 = 19;

/// What a thing is known by to move.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    /// Its shader moves it by itself: plants, flags, birds, waterfalls.
    Itself,
    /// Its bones move.
    Bones,
    /// It is water that looks for what it mirrors.
    Water,
}

/// Everything the game made a pipeline from.
struct Order {
    device: usize,
    /// Held for good, so that its address can't get another meaning.
    pipeline: ID3D12PipelineState,
    /// In 8-byte steps, because it holds addresses.
    stream: Vec<u64>,
    size: usize,
    parts: Vec<(u32, usize)>,
    water: bool,
    /// The name of the vertex shader without its folder.
    name: String,
    vertex: Arc<[u8]>,
    pixel: Arc<[u8]>,
    inputs: Vec<D3D12_INPUT_ELEMENT_DESC>,
    /// The names that `inputs` point to.
    names: Vec<Vec<u8>>,
    root: Option<ID3D12RootSignature>,
}

// SAFETY: the addresses in it are of its own memory, or of Direct3D 12 objects, which any thread may use.
unsafe impl Send for Order {}

/// Pipelines of things that hardly ever move. They get another form only once one does.
static LATER: LazyLock<Mutex<HashMap<usize, Order>>> = LazyLock::new(Default::default);
/// The same shader is in many pipelines.
static CODE: LazyLock<Mutex<HashMap<u64, Arc<[u8]>>>> = LazyLock::new(Default::default);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn shared(code: &[u8]) -> Arc<[u8]> {
    lock(&CODE).entry(hash(code)).or_insert_with(|| code.into()).clone()
}

static ORDERS: LazyLock<Sender<Order>> = LazyLock::new(|| {
    let (sender, receiver) = channel();
    std::thread::spawn(move || work(receiver));
    sender
});

/// # Safety
/// The place of such a part in a stream of the game, or in a copy of one.
unsafe fn read<T>(start: *const u8, at: usize) -> T {
    unsafe { start.add(at).cast::<T>().read_unaligned() }
}

/// # Safety
/// The place of such a part in a copy of a stream.
unsafe fn put<T>(start: *mut u8, at: usize, value: T) {
    unsafe { start.add(at).cast::<T>().write_unaligned(value) }
}

/// # Safety
/// The game's description of a shader.
unsafe fn code<'a>(shader: &D3D12_SHADER_BYTECODE) -> &'a [u8] {
    if shader.pShaderBytecode.is_null() {
        return &[];
    }
    unsafe { std::slice::from_raw_parts(shader.pShaderBytecode.cast(), shader.BytecodeLength) }
}

/// The game has just made a pipeline from these parts. If it draws something that can move, it can get a second one.
///
/// # Safety
/// What the game gave to `CreatePipelineState`, and what it got.
pub unsafe fn offer(device: usize, pipeline: usize, stream: &[u8], parts: &[(u32, usize)]) {
    let start = stream.as_ptr();
    let place = |kind: u32| parts.iter().find(|(k, _)| *k == kind).map(|(_, at)| *at);
    // SAFETY: as promised.
    unsafe {
        let Some(targets) = place(part::TARGETS).map(|at| read::<D3D12_RT_FORMAT_ARRAY>(start, at)) else { return };
        let shader = |kind| place(kind).map_or(&[][..], |at| code(&read(start, at)));
        let (vertex, pixel) = (shader(part::VERTEX), shader(part::PIXEL));
        let surface = targets.RTFormats[..] == motion::formats(false) && targets.NumRenderTargets == motion::TARGETS.len() as u32;
        let maybe_water = targets.NumRenderTargets == 1 && targets.RTFormats[0] == DXGI_FORMAT_R16G16B16A16_FLOAT;
        if !surface && !maybe_water {
            return;
        }
        // Shaders that only draw depth come first and have no colours.
        let (Some(name), Some(other)) = (shader::name(vertex), shader::name(pixel)) else { return };
        if maybe_water && !other.contains("_FwdSsr") {
            return;
        }
        if other.contains("Dpt") || OTHER_SHADERS.into_iter().any(|kind| !shader(kind).is_empty()) {
            return;
        }
        let layout = place(INPUTS).map(|at| read::<D3D12_INPUT_LAYOUT_DESC>(start, at)).unwrap_or_default();
        let mut inputs = Vec::new();
        let mut names = Vec::new();
        if !layout.pInputElementDescs.is_null() {
            inputs = std::slice::from_raw_parts(layout.pInputElementDescs, layout.NumElements as usize).to_vec();
            for input in &mut inputs {
                let mut name = input.SemanticName.as_bytes().to_vec();
                name.push(0);
                input.SemanticName = PCSTR(name.as_ptr());
                names.push(name);
            }
        }
        let root = place(part::ROOT_SIGNATURE).and_then(|at| {
            let raw = read::<*mut c_void>(start, at);
            ID3D12RootSignature::from_raw_borrowed(&raw).cloned()
        });
        let raw = pipeline as *mut c_void;
        let Some(pipeline) = ID3D12PipelineState::from_raw_borrowed(&raw).cloned() else { return };
        let mut copy = vec![0u64; stream.len().div_ceil(8)];
        std::ptr::copy_nonoverlapping(start, copy.as_mut_ptr().cast(), stream.len());
        let _ = ORDERS.send(Order {
            device,
            pipeline,
            stream: copy,
            size: stream.len(),
            parts: parts.to_vec(),
            water: maybe_water,
            name: name.rsplit('\\').next().unwrap_or_default().to_owned(),
            vertex: shared(vertex),
            pixel: shared(pixel),
            inputs,
            names,
            root,
        });
    }
}

/// Something drawn with this pipeline has moved.
pub fn request(pipeline: usize) {
    if let Some(order) = lock(&LATER).remove(&pipeline) {
        passes::replace(pipeline, Other::NONE);
        let _ = ORDERS.send(order);
    }
}

fn work(orders: Receiver<Order>) {
    // SAFETY: a plain call for this thread.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    let mut store = Store::open();
    let mut seen = std::collections::HashSet::new();
    for order in orders {
        if order.water {
            let Some(pixel) = store.water(&order.pixel) else { continue };
            if let Err(e) = make(order, [&[], pixel], Way::Water) {
                log!("a pipeline for water can't be made: {e}");
            }
            continue;
        }
        let pipeline = order.pipeline.as_raw() as usize;
        // Characters move by their bones, and some by themselves as well. Of the rest, a few move by themselves.
        let character = order.name.starts_with(['C', 'P']) || order.name.contains("_Skin");
        let itself = if character { None } else { store.vertex(&order.vertex, Way::Itself) };
        let (vertex, way) = match itself {
            Some(vertex) => (Some(vertex), Way::Itself),
            None if !textures::has_buffer() => continue,
            // First come, last served: a second time it is here because it moved.
            None if !character && seen.insert(pipeline) => {
                lock(&LATER).insert(pipeline, order);
                passes::replace(pipeline, Other::POSSIBLE);
                continue;
            }
            None => (store.vertex(&order.vertex, Way::Bones), Way::Bones),
        };
        let Some(shaders) = vertex.zip(store.pixel(&order.pixel)).map(<[_; 2]>::from) else { continue };
        match make(order, shaders, way) {
            Ok(()) => _ = CHANGED.fetch_add(1, Relaxed),
            Err(e) => log!("a pipeline for motion can't be made: {e}"),
        }
    }
}

/// Makes the second pipeline: with the changed shaders and, for motion, one more target.
fn make(mut order: Order, [vertex, pixel]: [&'static [u8]; 2], way: Way) -> windows::core::Result<()> {
    let start = order.stream.as_mut_ptr().cast::<u8>();
    let bytecode = |c: &'static [u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: c.as_ptr().cast(), BytecodeLength: c.len() };
    // SAFETY: the parts lie in the copy at the same places as in the game's stream, and everything they refer to is in the
    // order or lives forever.
    let made = unsafe {
        for (kind, at) in order.parts.iter().copied() {
            match kind {
                part::PIXEL => put(start, at, bytecode(pixel)),
                part::VERTEX if way == Way::Water => put(start, at, D3D12_SHADER_BYTECODE {
                    pShaderBytecode: order.vertex.as_ptr().cast(),
                    BytecodeLength: order.vertex.len(),
                }),
                part::TARGETS | BLEND if way == Way::Water => {}
                part::VERTEX => put(start, at, bytecode(vertex)),
                part::TARGETS => put(start, at, D3D12_RT_FORMAT_ARRAY {
                    RTFormats: motion::formats(true),
                    NumRenderTargets: motion::TARGETS.len() as u32 + 1,
                }),
                BLEND => {
                    let mut blend = read::<D3D12_BLEND_DESC>(start, at);
                    if !blend.IndependentBlendEnable.as_bool() {
                        blend.RenderTarget = [blend.RenderTarget[0]; 8];
                        blend.IndependentBlendEnable = true.into();
                    }
                    blend.RenderTarget[motion::TARGETS.len()] = D3D12_RENDER_TARGET_BLEND_DESC {
                        SrcBlend: D3D12_BLEND_ONE,
                        DestBlend: D3D12_BLEND_ZERO,
                        BlendOp: D3D12_BLEND_OP_ADD,
                        SrcBlendAlpha: D3D12_BLEND_ONE,
                        DestBlendAlpha: D3D12_BLEND_ZERO,
                        BlendOpAlpha: D3D12_BLEND_OP_ADD,
                        LogicOp: D3D12_LOGIC_OP_NOOP,
                        RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
                        ..Default::default()
                    };
                    put(start, at, blend);
                }
                INPUTS => put(start, at, D3D12_INPUT_LAYOUT_DESC {
                    pInputElementDescs: order.inputs.as_ptr(),
                    NumElements: order.inputs.len() as u32,
                }),
                READY_MADE => put(start, at, D3D12_CACHED_PIPELINE_STATE::default()),
                _ => {}
            }
        }
        passes::make(order.device, &D3D12_PIPELINE_STATE_STREAM_DESC {
            SizeInBytes: order.size,
            pPipelineStateSubobjectStream: start.cast(),
        })?
    };
    drop((order.names, order.root));
    // Names tell the test rig what is drawn.
    #[cfg(feature = "rig")]
    // SAFETY: a plain call.
    let _ = unsafe { made.SetName(&windows::core::HSTRING::from(format!("changed\\{}.ppo", order.name))) };
    // Both stay for as long as the game runs.
    let (old, new) = (ManuallyDrop::new(order.pipeline), ManuallyDrop::new(made));
    let new = new.as_raw() as usize;
    let new = match way {
        Way::Itself => Other::always(new),
        Way::Bones => Other::when_moving(new),
        Way::Water => Other::water(new),
    };
    passes::replace(old.as_raw() as usize, new);
    Ok(())
}

/// Changed shaders, also from earlier starts. An empty one stands for a shader that stays as it is.
struct Store {
    known: HashMap<u64, &'static [u8]>,
    file: Option<fs::File>,
    compiler: Option<Result<Compiler, String>>,
}

/// Goes up when the changes do.
const VERSION: &[u8; 16] = b"EldenQuality m02";

fn hash(data: &[u8]) -> u64 {
    data.iter().fold(0xCBF2_9CE4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01B3))
}

impl Store {
    fn open() -> Self {
        let path = module::own_path().with_file_name("EldenQuality.shaders");
        let old = fs::read(&path).unwrap_or_default();
        let mut known = HashMap::new();
        let mut good = 0;
        if old.starts_with(VERSION) {
            good = VERSION.len();
            // One after the other: which shader, how long, the changed one. The last can be cut off.
            while let Some(head) = old.get(good..good + 12) {
                let (key, size) = head.split_at(8);
                let size = u32::from_le_bytes(size.try_into().unwrap_or_default()) as usize;
                let Some(code) = old.get(good + 12..good + 12 + size) else { break };
                known.insert(u64::from_le_bytes(key.try_into().unwrap_or_default()), &*code.to_vec().leak());
                good += 12 + size;
            }
        }
        let file = if good > 0 {
            fs::OpenOptions::new().append(true).open(&path).ok().filter(|f| f.set_len(good as u64).is_ok())
        } else {
            fs::File::create(&path).ok().and_then(|mut f| f.write_all(VERSION).ok().map(|()| f))
        };
        Self { known, file, compiler: None }
    }

    fn vertex(&mut self, code: &[u8], way: Way) -> Option<&'static [u8]> {
        self.changed(code, way as u64, |c, code| {
            let text = c.text(code)?;
            match way {
                Way::Itself if !elden_motion::moves(&text) => Ok(None),
                _ => elden_motion::vertex(&text, way == Way::Bones).map(Some),
            }
        })
    }

    fn pixel(&mut self, code: &[u8]) -> Option<&'static [u8]> {
        self.changed(code, 0, |c, code| elden_motion::pixel(&c.text(code)?).map(Some))
    }

    fn water(&mut self, code: &[u8]) -> Option<&'static [u8]> {
        self.changed(code, Way::Water as u64, |c, code| elden_motion::water(&c.text(code)?).map(Some))
    }

    /// The changed form of a shader, None if it stays as it is.
    fn changed(
        &mut self,
        code: &[u8],
        way: u64,
        change: impl FnOnce(&Compiler, &[u8]) -> Result<Option<String>, String>,
    ) -> Option<&'static [u8]> {
        let key = hash(code) ^ way;
        if let Some(known) = self.known.get(&key) {
            return (!known.is_empty()).then_some(*known);
        }
        let compiler = self.compiler.get_or_insert_with(|| {
            Compiler::new().inspect_err(|e| log!("only the player will tell how it moves: {e}"))
        });
        let compiler = compiler.as_ref().ok()?;
        let new = change(compiler, code).and_then(|text| text.map(|t| compiler.code(&t)).transpose());
        let new = new.unwrap_or_else(|e| {
            log!("{} stays as it is: {e}", shader::name(code).unwrap_or_default());
            None
        });
        let new: &'static [u8] = new.unwrap_or_default().leak();
        self.known.insert(key, new);
        if let Some(file) = &mut self.file {
            let mut entry = key.to_le_bytes().to_vec();
            entry.extend((new.len() as u32).to_le_bytes());
            entry.extend(new);
            let _ = file.write_all(&entry);
        }
        (!new.is_empty()).then_some(new)
    }
}
