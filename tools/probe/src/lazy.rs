//! For runs in which the processor draws (`run.sh --cpu`): that driver keeps every shader in memory, and the game makes some ten
//! thousand pipelines, of which it uses a few hundred. So everyone gets a stand-in, and the pipeline itself is made when a command
//! list needs it for the first time.
use std::{
    collections::HashMap,
    ffi::c_void,
    mem::transmute,
    sync::{
        Arc, LazyLock, Mutex, MutexGuard,
        atomic::{AtomicU32, AtomicUsize, Ordering::*},
    },
};

use elden_common::{hook, log, shader};
use windows::{
    Win32::Graphics::Direct3D12::*,
    core::{GUID, IUnknown, Interface, PCSTR},
};

const NO_INTERFACE: i32 = 0x8000_4002_u32 as i32;
const NOT_FOUND: i32 = 0x887A_0002_u32 as i32;

static ORIGINALS: [AtomicUsize; 9] = [const { AtomicUsize::new(0) }; 9];
/// How many were asked for, and how many were made in the end.
static COUNTS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
/// The same shader is in many pipelines.
static CODE: LazyLock<Mutex<HashMap<u64, Arc<[u8]>>>> = LazyLock::new(Default::default);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

macro_rules! original {
    ($slot:expr, ($($type:ty),*) -> $result:ty, ($($arg:expr),*)) => {{
        // SAFETY: filled with the function of this signature before the detour went in.
        let f: unsafe extern "system" fn($($type),*) -> $result = unsafe { transmute(ORIGINALS[$slot].load(Relaxed)) };
        unsafe { f($($arg),*) }
    }};
}

enum What {
    Graphics(Box<D3D12_GRAPHICS_PIPELINE_STATE_DESC>),
    Compute(Box<D3D12_COMPUTE_PIPELINE_STATE_DESC>),
    /// In 8-byte steps, because it holds addresses.
    Stream(Vec<u64>, usize),
}

/// A description with everything it points to.
struct Order {
    what: What,
    _code: Vec<Arc<[u8]>>,
    _inputs: Vec<Vec<D3D12_INPUT_ELEMENT_DESC>>,
    _outputs: Vec<Vec<D3D12_SO_DECLARATION_ENTRY>>,
    _strides: Vec<Vec<u32>>,
    _names: Vec<Vec<u8>>,
    _root: Option<ID3D12RootSignature>,
}

#[derive(Default)]
struct Kept {
    code: Vec<Arc<[u8]>>,
    inputs: Vec<Vec<D3D12_INPUT_ELEMENT_DESC>>,
    outputs: Vec<Vec<D3D12_SO_DECLARATION_ENTRY>>,
    strides: Vec<Vec<u32>>,
    names: Vec<Vec<u8>>,
    root: Option<ID3D12RootSignature>,
}

/// # Safety
/// All of these: what somebody gave to Direct3D to make a pipeline.
impl Kept {
    unsafe fn shader(&mut self, shader: &mut D3D12_SHADER_BYTECODE) {
        if shader.pShaderBytecode.is_null() || shader.BytecodeLength == 0 {
            return;
        }
        let given = unsafe { std::slice::from_raw_parts(shader.pShaderBytecode.cast::<u8>(), shader.BytecodeLength) };
        let mut key = given.len() as u64 ^ 0xCBF2_9CE4_8422_2325;
        for c in given.chunks(8) {
            let mut word = [0; 8];
            word[..c.len()].copy_from_slice(c);
            key = (key ^ u64::from_le_bytes(word)).wrapping_mul(0x100_0000_01B3).rotate_left(23);
        }
        let own = lock(&CODE).entry(key).or_insert_with(|| given.into()).clone();
        shader.pShaderBytecode = own.as_ptr().cast();
        self.code.push(own);
    }

    unsafe fn name(&mut self, name: &mut PCSTR) {
        if !name.is_null() {
            let mut own = unsafe { name.as_bytes() }.to_vec();
            own.push(0);
            *name = PCSTR(own.as_ptr());
            self.names.push(own);
        }
    }

    unsafe fn layout(&mut self, layout: &mut D3D12_INPUT_LAYOUT_DESC) {
        if layout.pInputElementDescs.is_null() {
            return;
        }
        let mut own = unsafe { std::slice::from_raw_parts(layout.pInputElementDescs, layout.NumElements as usize) }.to_vec();
        for input in &mut own {
            unsafe { self.name(&mut input.SemanticName) };
        }
        layout.pInputElementDescs = own.as_ptr();
        self.inputs.push(own);
    }

    unsafe fn output(&mut self, output: &mut D3D12_STREAM_OUTPUT_DESC) {
        if !output.pSODeclaration.is_null() {
            let mut own = unsafe { std::slice::from_raw_parts(output.pSODeclaration, output.NumEntries as usize) }.to_vec();
            for entry in &mut own {
                unsafe { self.name(&mut entry.SemanticName) };
            }
            output.pSODeclaration = own.as_ptr();
            self.outputs.push(own);
        }
        if !output.pBufferStrides.is_null() {
            let own = unsafe { std::slice::from_raw_parts(output.pBufferStrides, output.NumStrides as usize) }.to_vec();
            output.pBufferStrides = own.as_ptr();
            self.strides.push(own);
        }
    }

    fn order(self, what: What) -> Order {
        Order {
            what,
            _code: self.code,
            _inputs: self.inputs,
            _outputs: self.outputs,
            _strides: self.strides,
            _names: self.names,
            _root: self.root,
        }
    }
}

/// Looks like an `ID3D12PipelineState`.
#[repr(C)]
struct Later {
    table: &'static [usize; 9],
    count: AtomicU32,
    device: usize,
    made: AtomicUsize,
    order: Mutex<Option<Order>>,
}

static TABLE: LazyLock<[usize; 9]> = LazyLock::new(|| {
    [
        query as *const () as usize,
        add as *const () as usize,
        release as *const () as usize,
        get_data as *const () as usize,
        set_data as *const () as usize,
        set_interface as *const () as usize,
        set_name as *const () as usize,
        get_device as *const () as usize,
        get_blob as *const () as usize,
    ]
});

unsafe extern "system" fn query(this: *const Later, iid: *const GUID, out: *mut *const Later) -> i32 {
    let known =
        [IUnknown::IID, ID3D12Object::IID, ID3D12DeviceChild::IID, ID3D12Pageable::IID, ID3D12PipelineState::IID].contains(unsafe { &*iid });
    unsafe {
        *out = if known { this } else { std::ptr::null() };
        if known {
            add(this);
        }
    }
    if known { 0 } else { NO_INTERFACE }
}
unsafe extern "system" fn add(this: *const Later) -> u32 {
    unsafe { (*this).count.fetch_add(1, Relaxed) + 1 }
}
unsafe extern "system" fn release(this: *const Later) -> u32 {
    let left = unsafe { (*this).count.fetch_sub(1, AcqRel) } - 1;
    if left == 0 {
        // SAFETY: made by `stand_in`, and this was the last one who knew it.
        let own = unsafe { Box::from_raw(this.cast_mut()) };
        let made = own.made.load(Acquire) as *mut c_void;
        if !made.is_null() {
            drop(unsafe { ID3D12PipelineState::from_raw(made) });
        }
    }
    left
}
unsafe extern "system" fn get_data(_: *const Later, _: usize, _: usize, _: usize) -> i32 {
    NOT_FOUND
}
unsafe extern "system" fn set_data(_: *const Later, _: usize, _: u32, _: usize) -> i32 {
    0
}
unsafe extern "system" fn set_interface(_: *const Later, _: usize, _: usize) -> i32 {
    0
}
unsafe extern "system" fn set_name(_: *const Later, _: usize) -> i32 {
    0
}
unsafe extern "system" fn get_device(this: *const Later, iid: *const GUID, out: *mut *mut c_void) -> i32 {
    unsafe {
        let device = (*this).device as *mut c_void;
        IUnknown::from_raw_borrowed(&device).map_or(NO_INTERFACE, |d| d.query(iid, out).0)
    }
}
unsafe extern "system" fn get_blob(_: *const Later, _: usize) -> i32 {
    NOT_FOUND
}

fn stand_in(device: usize, order: Order) -> usize {
    COUNTS[0].fetch_add(1, Relaxed);
    Box::into_raw(Box::new(Later {
        table: &TABLE,
        count: AtomicU32::new(1),
        device,
        made: AtomicUsize::new(0),
        order: Mutex::new(Some(order)),
    })) as usize
}

/// What Direct3D gets in place of a stand-in.
fn real(pipeline: usize) -> usize {
    // SAFETY: somebody's pipeline, alive during the call that names it. Every object starts with its table.
    let Some(own) = (unsafe { (pipeline as *const Later).as_ref() }) else { return 0 };
    if !std::ptr::eq(own.table, &*TABLE) {
        return pipeline;
    }
    let made = own.made.load(Acquire);
    if made != 0 {
        return made;
    }
    let mut order = lock(&own.order);
    if let Some(order) = order.take() {
        let mut out = 0usize;
        let id = &ID3D12PipelineState::IID;
        let result = match &order.what {
            What::Graphics(d) => original!(0, (usize, *const D3D12_GRAPHICS_PIPELINE_STATE_DESC, *const GUID, *mut usize) -> i32, (own.device, &**d, id, &mut out)),
            What::Compute(d) => original!(1, (usize, *const D3D12_COMPUTE_PIPELINE_STATE_DESC, *const GUID, *mut usize) -> i32, (own.device, &**d, id, &mut out)),
            What::Stream(d, size) => {
                let d = D3D12_PIPELINE_STATE_STREAM_DESC { SizeInBytes: *size, pPipelineStateSubobjectStream: d.as_ptr().cast_mut().cast() };
                original!(2, (usize, *const D3D12_PIPELINE_STATE_STREAM_DESC, *const GUID, *mut usize) -> i32, (own.device, &d, id, &mut out))
            }
        };
        if result < 0 {
            log!("lazy: a pipeline can't be made: {result:x}");
        }
        COUNTS[1].fetch_add(1, Relaxed);
        own.made.store(out, Release);
    }
    own.made.load(Acquire)
}

pub fn counts() -> String {
    format!("{} pipelines, {} of them made", COUNTS[0].load(Relaxed), COUNTS[1].load(Relaxed))
}

unsafe extern "system" fn graphics(device: usize, desc: *const D3D12_GRAPHICS_PIPELINE_STATE_DESC, _: usize, out: *mut usize) -> i32 {
    // SAFETY: a complete description. The copy points to copies.
    unsafe {
        let mut own = Box::new(std::ptr::read(desc));
        let mut kept = Kept { root: (*own.pRootSignature).clone(), ..Default::default() };
        for shader in [&mut own.VS, &mut own.PS, &mut own.DS, &mut own.HS, &mut own.GS] {
            kept.shader(shader);
        }
        kept.output(&mut own.StreamOutput);
        kept.layout(&mut own.InputLayout);
        own.CachedPSO = Default::default();
        if !out.is_null() {
            *out = stand_in(device, kept.order(What::Graphics(own)));
        }
    }
    0
}

unsafe extern "system" fn compute(device: usize, desc: *const D3D12_COMPUTE_PIPELINE_STATE_DESC, _: usize, out: *mut usize) -> i32 {
    // SAFETY: as above.
    unsafe {
        let mut own = Box::new(std::ptr::read(desc));
        let mut kept = Kept { root: (*own.pRootSignature).clone(), ..Default::default() };
        kept.shader(&mut own.CS);
        own.CachedPSO = Default::default();
        if !out.is_null() {
            *out = stand_in(device, kept.order(What::Compute(own)));
        }
    }
    0
}

unsafe extern "system" fn stream(device: usize, desc: *const D3D12_PIPELINE_STATE_STREAM_DESC, iid: usize, out: *mut usize) -> i32 {
    // SAFETY: as above; the parser stays inside of the description.
    unsafe {
        let size = (*desc).SizeInBytes;
        let given = std::slice::from_raw_parts((*desc).pPipelineStateSubobjectStream.cast::<u8>(), size);
        let parts = shader::stream(given);
        // An unknown part could point to something that is gone later.
        if parts.last().is_none_or(|(kind, at)| *kind > 25 || at + 4 > size) || out.is_null() {
            return original!(2, (usize, *const D3D12_PIPELINE_STATE_STREAM_DESC, usize, *mut usize) -> i32, (device, desc, iid, out));
        }
        let mut own = vec![0u64; size.div_ceil(8)];
        std::ptr::copy_nonoverlapping(given.as_ptr(), own.as_mut_ptr().cast(), size);
        let start = own.as_mut_ptr().cast::<u8>();
        let mut kept = Kept::default();
        for (kind, at) in parts {
            let place = start.add(at);
            match kind {
                0 => {
                    let raw = place.cast::<*mut c_void>().read_unaligned();
                    kept.root = ID3D12RootSignature::from_raw_borrowed(&raw).cloned();
                }
                1..=6 | 24 | 25 => kept.shader(&mut *place.cast()),
                7 => kept.output(&mut *place.cast()),
                12 => kept.layout(&mut *place.cast()),
                19 => place.cast::<D3D12_CACHED_PIPELINE_STATE>().write(Default::default()),
                _ => {}
            }
        }
        *out = stand_in(device, kept.order(What::Stream(own, size)));
    }
    0
}

unsafe extern "system" fn create_list(device: usize, node: u32, kind: i32, memory: usize, pipeline: usize, iid: usize, out: usize) -> i32 {
    original!(3, (usize, u32, i32, usize, usize, usize, usize) -> i32, (device, node, kind, memory, real(pipeline), iid, out))
}
unsafe extern "system" fn reset(list: usize, memory: usize, pipeline: usize) -> i32 {
    original!(4, (usize, usize, usize) -> i32, (list, memory, real(pipeline)))
}
unsafe extern "system" fn clear(list: usize, pipeline: usize) {
    original!(5, (usize, usize) -> (), (list, real(pipeline)))
}
unsafe extern "system" fn set(list: usize, pipeline: usize) {
    original!(6, (usize, usize) -> (), (list, real(pipeline)))
}

/// The game puts each new pipeline into a library, to keep them in a file. That would need them all at once.
unsafe extern "system" fn create_library(device: usize, blob: usize, size: usize, iid: usize, out: *mut *mut c_void) -> i32 {
    let result = original!(7, (usize, usize, usize, usize, *mut *mut c_void) -> i32, (device, blob, size, iid, out));
    if result >= 0 && !out.is_null() && ORIGINALS[8].load(Relaxed) == 0 {
        // SAFETY: the call succeeded, so there is a library; the index is the one of ID3D12PipelineLibrary.
        unsafe {
            let library = *out;
            ORIGINALS[8].store(library.cast::<*const usize>().read().add(8).read(), Relaxed);
            hook::method(library, 8, store as *const () as usize);
        }
    }
    result
}
unsafe extern "system" fn store(_: usize, _: usize, _: usize) -> i32 {
    0
}

/// Has to come before all others who look at pipelines.
pub fn device(device: &ID3D12Device) {
    if !crate::io::slow() || ORIGINALS[0].load(Relaxed) != 0 {
        return;
    }
    // SAFETY: plain calls; the indices are those of ID3D12Device, ID3D12Device2 and ID3D12GraphicsCommandList.
    unsafe {
        let made = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).and_then(|a: ID3D12CommandAllocator| {
            let l: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &a, None)?;
            l.Close()?;
            Ok((a, l))
        });
        let Ok((_memory, list)) = made else { return log!("lazy: no command list") };
        // Those who take a pipeline first, so that nobody ever hands over a stand-in that they don't know.
        for (object, index, slot, detour) in [
            (device.as_raw(), 12, 3, create_list as *const () as usize),
            (list.as_raw(), 10, 4, reset as *const () as usize),
            (list.as_raw(), 11, 5, clear as *const () as usize),
            (list.as_raw(), 25, 6, set as *const () as usize),
            (device.as_raw(), 44, 7, create_library as *const () as usize),
            (device.as_raw(), 10, 0, graphics as *const () as usize),
            (device.as_raw(), 11, 1, compute as *const () as usize),
            (device.as_raw(), 47, 2, stream as *const () as usize),
        ] {
            ORIGINALS[slot].store(object.cast::<*const usize>().read().add(index).read(), Relaxed);
            hook::method(object, index, detour);
        }
    }
    log!("pipelines are made when they are needed");
}
