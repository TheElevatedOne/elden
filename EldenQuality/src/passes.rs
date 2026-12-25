//! Recognises the steps of the game's frame. A pipeline is known by the name its shader had when the game was built, which
//! is still in it.
use std::{
    ffi::c_void,
    mem::transmute,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*},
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

use crate::{antialiasing, lists, rays, shaders};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Pass {
    Other,
    /// Gets depth and motion ready for the antialiasing.
    Prepare,
    Antialiasing,
    Sharpen,
    /// Collects what glows.
    Glow,
    /// Puts the menus over the picture.
    Menus,
    /// Makes a copy of the depth smaller.
    HalfDepth,
    /// Looks up the sun's shadows.
    SunShadow,
    /// Puts the light of the surroundings on the surfaces.
    Surroundings,
    /// Looks for reflections in the picture.
    ScreenReflections,
    /// Takes the half depth for the reflections of water.
    MirrorDepth,
    /// Makes smaller, blurred copies of the reflections.
    BlurReflections,
    /// Makes room in the sun's shadows for those that rays have found.
    ShadowShare,
    /// Bends plants and flags for the scene that rays meet.
    Wind,
}

/// What the names of the pixel shaders begin with.
const NAMES: [(&str, Pass); 12] = [
    ("PostProcess\\StencilAndMotionVectorPreprocess", Pass::Prepare),
    ("PostProcess\\TempAA", Pass::Antialiasing),
    ("PostProcess\\SharpenFilter", Pass::Sharpen),
    ("PostProcess\\EmissiveToGlow", Pass::Glow),
    ("SimpleShader\\GXSimple_BlendUI", Pass::Menus),
    ("PostProcess\\DepthScale2x2OutputDepth", Pass::HalfDepth),
    ("Renderer\\Filter\\GXScreenSpaceCascadedShadow", Pass::SunShadow),
    ("Renderer\\Filter\\GXLightDeferredAO", Pass::Surroundings),
    ("Renderer\\Filter\\GXSsrNew", Pass::ScreenReflections),
    ("Renderer\\Filter\\GXSsrConvertDepth", Pass::MirrorDepth),
    ("Renderer\\Filter\\GXSsrTexDownScale", Pass::BlurReflections),
    ("Renderer\\Filter\\GXRend_CompositeSeparatedShadowMaskBlendPass1", Pass::ShadowShare),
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

static ORIGINALS: [AtomicUsize; 7] = [const { AtomicUsize::new(0) }; 7];
static DEVICE: AtomicUsize = AtomicUsize::new(0);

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

    /// For water that leaves its normal where it would have put what it mirrors.
    pub fn water(pipeline: usize) -> Self {
        Self(pipeline | 4)
    }

    #[inline]
    pub fn is_water(self) -> bool {
        self.0 & 4 != 0
    }

    #[inline]
    pub fn of_water(self) -> Option<usize> {
        self.is_water().then_some(self.0 & !7)
    }

    /// The pipeline to use, for a thing that moves or doesn't.
    #[inline]
    pub fn pick(self, moving: impl FnOnce() -> bool) -> Option<usize> {
        #[cfg(feature = "rig")]
        if crate::settings::test(7, 0.0) == 3.0 && self.0 & 1 == 0 {
            return None;
        }
        (self.0 > 2 && !self.is_water() && (self.0 & 1 == 0 || moving())).then_some(self.0 & !7)
    }
}

/// The pass a pipeline belongs to, and its other form.
#[inline]
pub fn of(pipeline: usize) -> (Pass, Other) {
    let Some(known) = known(pipeline) else { return (Pass::Other, Other::NONE) };
    let number = known.pass.load(Relaxed) as u8;
    let pass = NAMES.iter().map(|(_, p)| *p).chain([Pass::Wind]).find(|p| *p as u8 == number).unwrap_or(Pass::Other);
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
    DEVICE.store(device.as_raw() as usize, Relaxed);
    // SAFETY: the indices are those of ID3D12Device, ID3D12Device1 and ID3D12Device2, which every device of Windows 10 is.
    unsafe {
        watch(device.as_raw(), 0, 10, create_graphics as *const () as usize);
        watch(device.as_raw(), 5, 11, create_compute as *const () as usize);
        if device.cast::<ID3D12Device2>().is_ok() {
            watch(device.as_raw(), 1, 47, create_from_parts as *const () as usize);
            watch(device.as_raw(), 2, 44, create_library as *const () as usize);
        }
    }
}

/// # Safety
/// A live object with this method.
unsafe fn watch(object: *mut c_void, slot: usize, index: usize, detour: usize) {
    // SAFETY: as promised. The original is stored first: another thread may call as soon as the table is changed.
    unsafe {
        ORIGINALS[slot].store(object.cast::<*const usize>().read().add(index).read(), Relaxed);
        hook::method(object, index, detour);
    }
}

/// The game keeps its pipelines in a file when it is left. From the next start on it gets nearly all of them out of that,
/// not from the device.
unsafe extern "system" fn create_library(device: usize, blob: usize, size: usize, riid: usize, out: *mut *mut c_void) -> i32 {
    let result = original!(2, (usize, usize, usize, usize, *mut *mut c_void) -> i32, (device, blob, size, riid, out));
    if result >= 0 && !out.is_null() {
        static DONE: AtomicBool = AtomicBool::new(false);
        // SAFETY: the call succeeded, so there is a library.
        unsafe {
            let library = *out;
            let newer = windows::core::IUnknown::from_raw_borrowed(&library).is_some_and(|l| l.cast::<ID3D12PipelineLibrary1>().is_ok());
            if newer && !DONE.swap(true, Relaxed) {
                watch(library, 3, 9, load_graphics as *const () as usize);
                watch(library, 6, 10, load_compute as *const () as usize);
                watch(library, 4, 13, load_from_parts as *const () as usize);
            }
        }
    }
    result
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

/// Of the compute shaders only those matter that bend plants and flags. Characters have a skin and names with C or P.
fn made_compute(pipeline: usize, code: &[u8]) {
    let name = shader::name(code).unwrap_or_default();
    let file = name.rsplit('\\').next().unwrap_or_default();
    let wind = file.contains("_Animation") && !file.contains("_Skin") && (file.starts_with("SpeedTree") || file.starts_with("M["));
    if wind || known(pipeline).is_some() {
        remember(pipeline, |k| {
            k.pass.store(if wind { Pass::Wind } else { Pass::Other } as u64, Relaxed);
            k.other.store(0, Relaxed);
        });
    }
}

unsafe extern "system" fn create_compute(device: usize, desc: *const D3D12_COMPUTE_PIPELINE_STATE_DESC, riid: usize, out: *mut usize) -> i32 {
    let result = original!(5, (usize, *const D3D12_COMPUTE_PIPELINE_STATE_DESC, usize, *mut usize) -> i32, (device, desc, riid, out));
    if result >= 0 && !out.is_null() {
        // SAFETY: the call succeeded with this description.
        unsafe { made_compute(*out, code(&(*desc).CS)) };
    }
    result
}

unsafe extern "system" fn load_compute(
    library: usize,
    name: usize,
    desc: *const D3D12_COMPUTE_PIPELINE_STATE_DESC,
    riid: usize,
    out: *mut usize,
) -> i32 {
    let result =
        original!(6, (usize, usize, *const D3D12_COMPUTE_PIPELINE_STATE_DESC, usize, *mut usize) -> i32, (library, name, desc, riid, out));
    if result >= 0 && !out.is_null() {
        // SAFETY: as above.
        unsafe { made_compute(*out, code(&(*desc).CS)) };
    }
    result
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

unsafe extern "system" fn load_graphics(
    library: usize,
    name: usize,
    desc: *const D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    riid: usize,
    out: *mut usize,
) -> i32 {
    let result =
        original!(3, (usize, usize, *const D3D12_GRAPHICS_PIPELINE_STATE_DESC, usize, *mut usize) -> i32, (library, name, desc, riid, out));
    if result >= 0 && !out.is_null() {
        // SAFETY: as above.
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
        // SAFETY: the call succeeded with this description.
        unsafe { made_from_parts(*out, &*desc) };
    }
    result
}

unsafe extern "system" fn load_from_parts(
    library: usize,
    name: usize,
    desc: *const D3D12_PIPELINE_STATE_STREAM_DESC,
    riid: usize,
    out: *mut usize,
) -> i32 {
    let result =
        original!(4, (usize, usize, *const D3D12_PIPELINE_STATE_STREAM_DESC, usize, *mut usize) -> i32, (library, name, desc, riid, out));
    if result >= 0 && !out.is_null() {
        // SAFETY: as above.
        unsafe { made_from_parts(*out, &*desc) };
    }
    result
}

/// # Safety
/// The description that this pipeline was just made from.
unsafe fn made_from_parts(pipeline: usize, desc: &D3D12_PIPELINE_STATE_STREAM_DESC) {
    // SAFETY: as promised.
    unsafe {
        let start = desc.pPipelineStateSubobjectStream.cast::<u8>();
        let stream = std::slice::from_raw_parts(start, desc.SizeInBytes);
        let parts = shader::stream(stream);
        let (mut pixel, mut format): (&[u8], _) = (&[], DXGI_FORMAT_UNKNOWN);
        for (kind, at) in parts.iter().copied() {
            match kind {
                shader::part::PIXEL => pixel = code(&start.add(at).cast::<D3D12_SHADER_BYTECODE>().read_unaligned()),
                shader::part::TARGETS => format = start.add(at).cast::<DXGI_FORMAT>().read_unaligned(),
                _ => {}
            }
        }
        made(pipeline, pixel, format);
        let _ = catch_unwind(|| shaders::offer(DEVICE.load(Relaxed), pipeline, stream, &parts));
    }
}

/// Called instead of the draw of a pass that matters. True if the game's own draw isn't needed anymore.
pub fn replaced(list: usize) -> bool {
    // SAFETY: the state of the list this thread records.
    let (pass, pipeline) = unsafe {
        let state = &*lists::state(list);
        (state.pass, state.pipeline)
    };
    let work = || match pass {
        Pass::Other | Pass::Wind => false,
        Pass::Prepare => antialiasing::prepare(list),
        Pass::Antialiasing => antialiasing::antialias(list, format(pipeline)),
        Pass::Sharpen => antialiasing::sharpen(list, format(pipeline)),
        Pass::Glow => {
            antialiasing::see_glow(list);
            false
        }
        Pass::Menus => antialiasing::before_menus(list),
        Pass::HalfDepth => {
            rays::see_depth(list);
            false
        }
        Pass::SunShadow => {
            rays::see_shadow(list);
            false
        }
        Pass::Surroundings => {
            rays::light(list);
            false
        }
        Pass::ScreenReflections => rays::screen_reflections(list),
        Pass::MirrorDepth => {
            rays::see_mirror_depth(list);
            false
        }
        Pass::BlurReflections => {
            rays::water(list);
            false
        }
        Pass::ShadowShare => rays::without_shadows(),
    };
    catch_unwind(AssertUnwindSafe(work)).unwrap_or(false)
}
