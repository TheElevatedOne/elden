//! Recognises the steps of the game's frame. A pipeline is known by the name its shader had when the game was built, which
//! is still in it.
use std::{
    ffi::c_void,
    mem::transmute,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering::*},
    },
};

use elden_common::{hook, log, shader};
use windows::{
    Win32::Graphics::{
        Direct3D12::*,
        Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_UNKNOWN},
    },
    core::Interface,
};

use crate::{antialiasing, lists, shaders};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Pass {
    Other,
    /// Gets depth and motion ready for the antialiasing.
    Prepare,
    Antialiasing,
    Sharpen,
}

/// What the names of the pixel shaders begin with.
const NAMES: [(&str, Pass); 3] = [
    ("PostProcess\\StencilAndMotionVectorPreprocess", Pass::Prepare),
    ("PostProcess\\TempAA", Pass::Antialiasing),
    ("PostProcess\\SharpenFilter", Pass::Sharpen),
];

/// The pipelines that matter. Few, so nearly every look ends at an empty place.
const SIZE: usize = 8192;
static KNOWN: [Known; SIZE] = [const { Known { pipeline: AtomicUsize::new(0), pass: AtomicU64::new(0), other: AtomicUsize::new(0) } }; SIZE];

struct Known {
    pipeline: AtomicUsize,
    /// The pass, and above it the format of the target.
    pass: AtomicU64,
    /// The same pipeline with changed shaders, 0 for none; see `Other`.
    other: AtomicUsize,
}

static ORIGINALS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

macro_rules! original {
    ($slot:expr, ($($type:ty),*) -> $result:ty, ($($arg:expr),*)) => {{
        // SAFETY: filled with the function of this signature before the detour went in.
        let f: unsafe extern "system" fn($($type),*) -> $result = unsafe { transmute(ORIGINALS[$slot].load(Relaxed)) };
        unsafe { f($($arg),*) }
    }};
}

fn slot(pipeline: usize) -> usize {
    (pipeline >> 5).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 51
}

#[inline]
fn known(pipeline: usize) -> Option<&'static Known> {
    let mut i = slot(pipeline);
    loop {
        match KNOWN[i].pipeline.load(Acquire) {
            0 => return None,
            p if p == pipeline => return Some(&KNOWN[i]),
            _ => i = (i + 1) % SIZE,
        }
    }
}

/// The same pipeline with changed shaders, which also write down motion.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Other(usize);

impl Other {
    pub const NONE: Other = Other(0);
    /// There is none, but it can be made when something drawn with this pipeline moves.
    pub const POSSIBLE: Other = Other(2);

    /// For what moves by itself.
    pub fn always(pipeline: usize) -> Self {
        Self(pipeline)
    }

    /// For things that only sometimes move.
    pub fn when_moving(pipeline: usize) -> Self {
        Self(pipeline | 1)
    }

    /// The pipeline to use, for a thing that moves or doesn't.
    #[inline]
    pub fn pick(self, moving: impl FnOnce() -> bool) -> Option<usize> {
        #[cfg(feature = "rig")]
        if crate::settings::test(7, 0.0) == 3.0 && self.0 & 1 == 0 {
            return None;
        }
        (self.0 > 2 && (self.0 & 1 == 0 || moving())).then_some(self.0 & !7)
    }
}

/// The pass a pipeline belongs to, and its other form.
#[inline]
pub fn of(pipeline: usize) -> (Pass, Other) {
    let Some(known) = known(pipeline) else { return (Pass::Other, Other::NONE) };
    let pass = match known.pass.load(Relaxed) as u8 {
        1 => Pass::Prepare,
        2 => Pass::Antialiasing,
        3 => Pass::Sharpen,
        _ => Pass::Other,
    };
    (pass, Other(known.other.load(Relaxed)))
}

/// The format of the first target of a pipeline that matters.
pub fn format(pipeline: usize) -> DXGI_FORMAT {
    DXGI_FORMAT(known(pipeline).map_or(0, |k| k.pass.load(Relaxed) >> 8) as i32)
}

/// Changes what is known about a pipeline.
fn remember(pipeline: usize, change: impl FnOnce(&Known)) {
    static WRITING: Mutex<()> = Mutex::new(());
    let _writing = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let mut i = slot(pipeline);
    for _ in 0..SIZE / 2 {
        let known = &KNOWN[i];
        let address = known.pipeline.load(Relaxed);
        if address == pipeline || address == 0 {
            change(known);
            known.pipeline.store(pipeline, Release);
            return;
        }
        i = (i + 1) % SIZE;
    }
    log!("too many pipelines to remember");
}

/// The pipeline to use in place of this one while there is a target for motion.
pub fn replace(pipeline: usize, other: Other) {
    remember(pipeline, |k| k.other.store(other.0, Relaxed));
}

/// Makes a pipeline without anyone noticing.
///
/// # Safety
/// The device and a complete description, as for `ID3D12Device2::CreatePipelineState`.
pub unsafe fn make(device: usize, desc: &D3D12_PIPELINE_STATE_STREAM_DESC) -> windows::core::Result<ID3D12PipelineState> {
    let mut out = 0usize;
    let result = original!(1, (usize, *const D3D12_PIPELINE_STATE_STREAM_DESC, *const windows::core::GUID, *mut usize) -> i32,
        (device, desc, &ID3D12PipelineState::IID, &mut out));
    windows::core::HRESULT(result).ok()?;
    // SAFETY: the call succeeded and gave this interface.
    Ok(unsafe { ID3D12PipelineState::from_raw(out as *mut c_void) })
}

/// # Safety
/// The game's device, before it is used for anything.
pub unsafe fn follow(device: &ID3D12Device) {
    // SAFETY: the indices are those of ID3D12Device and ID3D12Device2, which every device of Windows 10 is.
    unsafe {
        let object = device.as_raw() as *const c_void;
        let methods = [(10, create_graphics as *const () as usize), (47, create_from_parts as *const () as usize)];
        for (slot, (index, detour)) in methods.into_iter().enumerate() {
            if index == 47 && device.cast::<ID3D12Device2>().is_err() {
                continue;
            }
            ORIGINALS[slot].store(object.cast::<*const usize>().read().add(index).read(), Relaxed);
            hook::method(object, index, detour);
        }
    }
}

/// # Safety
/// The game's description of a shader.
unsafe fn code<'a>(shader: &D3D12_SHADER_BYTECODE) -> &'a [u8] {
    if shader.pShaderBytecode.is_null() {
        return &[];
    }
    unsafe { std::slice::from_raw_parts(shader.pShaderBytecode.cast(), shader.BytecodeLength) }
}

fn made(pipeline: usize, pixel: &[u8], format: DXGI_FORMAT) {
    let name = shader::name(pixel).unwrap_or_default();
    let pass = NAMES.iter().find(|(n, _)| name.starts_with(n)).map_or(Pass::Other, |(_, p)| *p);
    // An address can be used again for a pipeline that doesn't matter.
    if pass != Pass::Other || known(pipeline).is_some() {
        remember(pipeline, |k| {
            k.pass.store(pass as u64 | (format.0 as u64) << 8, Relaxed);
            k.other.store(0, Relaxed);
        });
    }
}

unsafe extern "system" fn create_graphics(
    device: usize,
    desc: *const D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    riid: usize,
    out: *mut usize,
) -> i32 {
    let result = original!(0, (usize, *const D3D12_GRAPHICS_PIPELINE_STATE_DESC, usize, *mut usize) -> i32, (device, desc, riid, out));
    if result >= 0 && !out.is_null() {
        // SAFETY: the call succeeded with this description.
        unsafe { made(*out, code(&(*desc).PS), (*desc).RTVFormats[0]) };
    }
    result
}

unsafe extern "system" fn create_from_parts(
    device: usize,
    desc: *const D3D12_PIPELINE_STATE_STREAM_DESC,
    riid: usize,
    out: *mut usize,
) -> i32 {
    let result = original!(1, (usize, *const D3D12_PIPELINE_STATE_STREAM_DESC, usize, *mut usize) -> i32, (device, desc, riid, out));
    if result >= 0 && !out.is_null() {
        // SAFETY: the call succeeded with this description, and the parts are inside of it.
        unsafe {
            let start = (*desc).pPipelineStateSubobjectStream.cast::<u8>();
            let stream = std::slice::from_raw_parts(start, (*desc).SizeInBytes);
            let parts = shader::stream(stream);
            let (mut pixel, mut format): (&[u8], _) = (&[], DXGI_FORMAT_UNKNOWN);
            for (kind, at) in parts.iter().copied() {
                match kind {
                    shader::part::PIXEL => pixel = code(&start.add(at).cast::<D3D12_SHADER_BYTECODE>().read_unaligned()),
                    shader::part::TARGETS => format = start.add(at).cast::<DXGI_FORMAT>().read_unaligned(),
                    _ => {}
                }
            }
            made(*out, pixel, format);
            let _ = catch_unwind(|| shaders::offer(device, *out, stream, &parts));
        }
    }
    result
}

/// Called instead of the draw of a pass that matters. True if the game's own draw isn't needed anymore.
pub fn replaced(list: usize) -> bool {
    // SAFETY: the state of the list this thread records.
    let (pass, pipeline) = unsafe {
        let state = &*lists::state(list);
        (state.pass, state.pipeline)
    };
    let work = || match pass {
        Pass::Other => false,
        Pass::Prepare => antialiasing::prepare(list),
        Pass::Antialiasing => antialiasing::antialias(list, format(pipeline)),
        Pass::Sharpen => antialiasing::sharpen(list, format(pipeline)),
    };
    catch_unwind(AssertUnwindSafe(work)).unwrap_or(false)
}
