//! With `ELDEN_MERGE=1`: knows the names of all pipelines, so that `without NAME` can leave out what is drawn or worked out with them.
use std::{
    cell::Cell,
    collections::HashMap,
    ffi::c_void,
    mem::transmute,
    sync::{
        LazyLock, Mutex, RwLock,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
};

use elden_common::{hook, shader};
use windows::{Win32::Graphics::Direct3D12::*, core::Interface};

static GRAPHICS: AtomicUsize = AtomicUsize::new(0);
static COMPUTE: AtomicUsize = AtomicUsize::new(0);
static STREAM: AtomicUsize = AtomicUsize::new(0);
static SET: AtomicUsize = AtomicUsize::new(0);

static NAMES: LazyLock<Mutex<HashMap<usize, String>>> = LazyLock::new(Default::default);
static WITHOUT: RwLock<Vec<String>> = RwLock::new(Vec::new());
static OUT: LazyLock<RwLock<std::collections::HashSet<usize>>> = LazyLock::new(Default::default);
static ANY: AtomicBool = AtomicBool::new(false);

thread_local! {
    static LEFT_OUT: Cell<bool> = const { Cell::new(false) };
}

/// Whether the pipeline that this thread has set last is left out.
pub fn left_out() -> bool {
    ANY.load(Relaxed) && LEFT_OUT.get()
}

pub fn without(names: Vec<String>) -> usize {
    let mut out = OUT.write().unwrap_or_else(|e| e.into_inner());
    out.clear();
    if !names.is_empty() {
        let mut known = NAMES.lock().unwrap_or_else(|e| e.into_inner());
        // Changed shaders have no name of their own, but their pipelines were given one afterwards.
        for (pipeline, name) in known.iter_mut().filter(|(_, n)| n.starts_with("ownps")) {
            if let Some(given) = crate::capture::given_name(*pipeline) {
                *name = given;
            }
        }
        out.extend(known.iter().filter(|(_, n)| names.iter().any(|w| n.contains(w.as_str()))).map(|(p, _)| *p));
    }
    ANY.store(!out.is_empty(), Relaxed);
    *WITHOUT.write().unwrap_or_else(|e| e.into_inner()) = names;
    out.len()
}

/// # Safety
/// A shader's code as the game hands it over.
unsafe fn code<'a>(b: &D3D12_SHADER_BYTECODE) -> &'a [u8] {
    // SAFETY: as the caller says.
    if b.pShaderBytecode.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(b.pShaderBytecode.cast(), b.BytecodeLength) } }
}

fn keep(pipeline: usize, vs: &[u8], ps: &[u8], cs: &[u8]) {
    // They stay alive, so that they can be asked for their names later.
    let raw = pipeline as *mut c_void;
    // SAFETY: a pipeline that was just made.
    std::mem::forget(unsafe { ID3D12PipelineState::from_raw_borrowed(&raw) }.cloned());
    let name = |s: &[u8], what: &str| if s.is_empty() { String::new() } else { shader::name(s).unwrap_or_else(|| format!("{what}{}", s.len())) };
    let name = format!("{} {} {}", name(ps, "ownps"), name(vs, "ownvs"), name(cs, "own"));
    if WITHOUT.read().is_ok_and(|w| w.iter().any(|w| name.contains(w.as_str()))) {
        OUT.write().unwrap_or_else(|e| e.into_inner()).insert(pipeline);
    }
    NAMES.lock().unwrap_or_else(|e| e.into_inner()).insert(pipeline, name);
}

unsafe extern "system" fn graphics(this: usize, desc: *const D3D12_GRAPHICS_PIPELINE_STATE_DESC, riid: usize, out: *mut usize) -> i32 {
    // SAFETY: the original with its own arguments, and the game's description.
    unsafe {
        let r = transmute::<usize, unsafe extern "system" fn(usize, *const D3D12_GRAPHICS_PIPELINE_STATE_DESC, usize, *mut usize) -> i32>(
            GRAPHICS.load(Relaxed),
        )(this, desc, riid, out);
        if r >= 0 && !out.is_null() {
            keep(*out, code(&(*desc).VS), code(&(*desc).PS), &[]);
        }
        r
    }
}

unsafe extern "system" fn compute(this: usize, desc: *const D3D12_COMPUTE_PIPELINE_STATE_DESC, riid: usize, out: *mut usize) -> i32 {
    // SAFETY: as above.
    unsafe {
        let r = transmute::<usize, unsafe extern "system" fn(usize, *const D3D12_COMPUTE_PIPELINE_STATE_DESC, usize, *mut usize) -> i32>(
            COMPUTE.load(Relaxed),
        )(this, desc, riid, out);
        if r >= 0 && !out.is_null() {
            keep(*out, &[], &[], code(&(*desc).CS));
        }
        r
    }
}

unsafe extern "system" fn stream(this: usize, desc: *const D3D12_PIPELINE_STATE_STREAM_DESC, riid: usize, out: *mut usize) -> i32 {
    // SAFETY: as above; the parser stays inside of the description.
    unsafe {
        let r = transmute::<usize, unsafe extern "system" fn(usize, *const D3D12_PIPELINE_STATE_STREAM_DESC, usize, *mut usize) -> i32>(
            STREAM.load(Relaxed),
        )(this, desc, riid, out);
        if r >= 0 && !out.is_null() {
            let data = std::slice::from_raw_parts((*desc).pPipelineStateSubobjectStream.cast::<u8>(), (*desc).SizeInBytes);
            let parts = shader::stream(data);
            // Kinds: 1 vertex, 2 pixel, 6 compute shader.
            let part = |kind: u32| {
                let at = parts.iter().find(|(k, _)| *k == kind)?.1;
                Some(code(&data.as_ptr().add(at).cast::<D3D12_SHADER_BYTECODE>().read_unaligned()))
            };
            keep(*out, part(1).unwrap_or_default(), part(2).unwrap_or_default(), part(6).unwrap_or_default());
        }
        r
    }
}

unsafe extern "system" fn set(list: usize, pipeline: usize) {
    if ANY.load(Relaxed) {
        LEFT_OUT.set(OUT.read().is_ok_and(|o| o.contains(&pipeline)));
    }
    // SAFETY: the original with its own arguments.
    unsafe { transmute::<usize, unsafe extern "system" fn(usize, usize)>(SET.load(Relaxed))(list, pipeline) }
}

/// # Safety
/// The game's device before it is used, and one of its command lists.
pub unsafe fn follow(device: &ID3D12Device, list: *mut c_void) {
    // SAFETY: tables of functions, and the indices from their definitions.
    unsafe {
        let object = device.as_raw();
        let table = object.cast::<*const usize>().read();
        for (index, was, detour) in [
            (10, &GRAPHICS, graphics as *const () as usize),
            (11, &COMPUTE, compute as *const () as usize),
            (47, &STREAM, stream as *const () as usize),
        ] {
            was.store(table.add(index).read(), Relaxed);
            hook::method(object, index, detour);
        }
        SET.store(list.cast::<*const usize>().read().add(25).read(), Relaxed);
        hook::method(list, 25, set as *const () as usize);
    }
}
