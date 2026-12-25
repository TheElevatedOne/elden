//! Finds out which texture a shader of the game is about to read. The game writes a view of each texture into a private heap
//! when it makes the texture, and copies that view into the visible heap right before a draw.
use std::{
    collections::HashMap,
    ffi::c_void,
    mem::transmute,
    sync::{
        LazyLock, Mutex, MutexGuard,
        atomic::{AtomicU32, AtomicUsize, Ordering::*},
    },
};

use elden_common::{
    hook, log,
    shader::{Place, RootSignature},
};
use windows::{
    Win32::{
        Graphics::{Direct3D::ID3DBlob, Direct3D12::*, Dxgi::Common::*},
        System::{
            LibraryLoader::{GetModuleHandleW, GetProcAddress},
            Threading::GetCurrentThreadId,
        },
    },
    core::{GUID, HRESULT, Interface, s, w},
};

use crate::{
    afterlife,
    lists::{self, GRAPHICS},
    rays,
};

/// Views of textures that are drawn into, by their place in the private heap. All others don't matter here.
static VIEWS: LazyLock<Mutex<HashMap<usize, usize>>> = LazyLock::new(Default::default);
/// The textures that can be drawn into, by the place of their view.
static TARGETS: LazyLock<Mutex<HashMap<usize, Target>>> = LazyLock::new(Default::default);
static ROOTS: LazyLock<Mutex<HashMap<usize, RootSignature>>> = LazyLock::new(Default::default);

/// The threads whose copies are written down, 0 for none, and what they copied. Few at a time draw a pass that matters.
static WATCHED: [(AtomicU32, Mutex<Vec<(usize, usize)>>); 8] = [const { (AtomicU32::new(0), Mutex::new(Vec::new())) }; 8];
static WATCHING: AtomicU32 = AtomicU32::new(0);
static TARGET_STEP: AtomicUsize = AtomicUsize::new(0);
static ORIGINALS: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

#[derive(Clone, Copy)]
pub struct Target {
    pub format: DXGI_FORMAT,
    pub size: [u32; 2],
    pub resource: usize,
}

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

/// # Safety
/// The game's device, before it is used for anything.
pub unsafe fn follow(device: &ID3D12Device) {
    let object = device.as_raw() as *const c_void;
    let methods: [(usize, usize); 4] = [
        (16, create_root as *const () as usize),
        (18, create_view as *const () as usize),
        (24, copy as *const () as usize),
        (20, create_target as *const () as usize),
    ];
    // SAFETY: the indices are those of ID3D12Device.
    unsafe {
        TARGET_STEP.store(device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) as usize, Relaxed);
        for (slot, (index, detour)) in methods.into_iter().enumerate() {
            ORIGINALS[slot].store(object.cast::<*const usize>().read().add(index).read(), Relaxed);
            hook::method(object, index, detour);
        }
    }
}

unsafe extern "system" fn create_root(device: usize, node: u32, data: *const u8, size: usize, riid: usize, out: *mut usize) -> i32 {
    // SAFETY: the game's data.
    let given = unsafe { std::slice::from_raw_parts(data, size) };
    let root = RootSignature::read(given);
    // The one for surfaces is known by the buffer that tells the vertex shader, and only that, which thing is drawn.
    let surfaces = root.as_ref().is_some_and(|r| r.places.contains_key(&(D3D12_SHADER_VISIBILITY_VERTEX.0 as u32, 't', 25)));
    let bigger = if surfaces { with_buffer(given) } else { None };
    let used = bigger.as_deref().unwrap_or(given);
    let result =
        original!(0, (usize, u32, *const u8, usize, usize, *mut usize) -> i32, (device, node, used.as_ptr(), used.len(), riid, out));
    if result >= 0 && !out.is_null() {
        if let Some(root) = root {
            // SAFETY: the call succeeded.
            let made = unsafe { *out };
            if bigger.is_some() {
                let place = &WITH_BUFFER[NEXT.fetch_add(1, Relaxed) % WITH_BUFFER.len()];
                place.1.store(root.parameters, Relaxed);
                place.0.store(made, Release);
            }
            lock(&ROOTS).insert(made, root);
        }
    }
    result
}

/// The game's root signatures for surfaces, and the number of the parameter that was put behind their own.
static WITH_BUFFER: [(AtomicUsize, AtomicU32); 4] = [const { (AtomicUsize::new(0), AtomicU32::new(0)) }; 4];
static NEXT: AtomicUsize = AtomicUsize::new(0);

/// Whether shaders can be given the mod's buffer.
pub fn has_buffer() -> bool {
    NEXT.load(Relaxed) > 0
}

/// Which parameter of a root signature takes the mod's buffer.
#[inline]
pub fn buffer_at(root: usize) -> Option<u32> {
    WITH_BUFFER.iter().find(|(r, _)| root != 0 && r.load(Acquire) == root).map(|(_, p)| p.load(Relaxed))
}

/// The same root signature with one more parameter: the address of a buffer for vertex shaders.
fn with_buffer(data: &[u8]) -> Option<Vec<u8>> {
    type Read = unsafe extern "system" fn(*const c_void, usize, *const GUID, *mut *mut c_void) -> HRESULT;
    type Write =
        unsafe extern "system" fn(*const D3D12_ROOT_SIGNATURE_DESC, D3D_ROOT_SIGNATURE_VERSION, *mut *mut c_void, *mut *mut c_void) -> HRESULT;
    // SAFETY: both functions have these signatures in d3d12.h; the library is the one that calls here.
    unsafe {
        let library = GetModuleHandleW(w!("d3d12.dll")).ok()?;
        let read: Read = transmute(GetProcAddress(library, s!("D3D12CreateRootSignatureDeserializer"))?);
        let write: Write = transmute(GetProcAddress(library, s!("D3D12SerializeRootSignature"))?);
        let mut reader = std::ptr::null_mut();
        read(data.as_ptr().cast(), data.len(), &ID3D12RootSignatureDeserializer::IID, &mut reader).ok().ok()?;
        let reader = ID3D12RootSignatureDeserializer::from_raw(reader);
        let mut desc = *reader.GetRootSignatureDesc();
        let mut parameters = std::slice::from_raw_parts(desc.pParameters, desc.NumParameters as usize).to_vec();
        parameters.push(D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: 0, RegisterSpace: elden_motion::SPACE },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_VERTEX,
        });
        desc.pParameters = parameters.as_ptr();
        desc.NumParameters = parameters.len() as u32;
        let (mut out, mut errors) = (std::ptr::null_mut(), std::ptr::null_mut());
        let result = write(&desc, D3D_ROOT_SIGNATURE_VERSION_1_0, &mut out, &mut errors);
        if let Err(e) = result.ok() {
            log!("the game's root signature stays as it is: {e}");
            return None;
        }
        let out = ID3DBlob::from_raw(out);
        Some(std::slice::from_raw_parts(out.GetBufferPointer().cast::<u8>(), out.GetBufferSize()).to_vec())
    }
}

unsafe extern "system" fn create_view(device: usize, resource: *mut c_void, desc: usize, place: usize) {
    // SAFETY: the resource is the game's argument, or null.
    let target = unsafe {
        ID3D12Resource::from_raw_borrowed(&resource).is_some_and(|r| {
            let d = r.GetDesc();
            let drawn = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
            let target = d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D && d.Flags.0 & drawn.0 != 0;
            if target {
                afterlife::see(r, &d);
            }
            target
        })
    };
    {
        let mut views = lock(&VIEWS);
        if target {
            views.insert(place, resource as usize);
        } else {
            views.remove(&place);
        }
    }
    original!(1, (usize, *mut c_void, usize, usize) -> (), (device, resource, desc, place))
}

unsafe extern "system" fn create_target(device: usize, resource: *mut c_void, desc: *const D3D12_RENDER_TARGET_VIEW_DESC, place: usize) {
    // SAFETY: the game's arguments.
    let target = unsafe {
        ID3D12Resource::from_raw_borrowed(&resource).map(|r| {
            let d = r.GetDesc();
            let format = desc.as_ref().map_or(DXGI_FORMAT_UNKNOWN, |v| v.Format);
            Target {
                format: if format == DXGI_FORMAT_UNKNOWN { d.Format } else { format },
                size: [d.Width as u32, d.Height],
                resource: r.as_raw() as usize,
            }
        })
    };
    {
        let mut targets = lock(&TARGETS);
        match target {
            Some(t) => targets.insert(place, t),
            None => targets.remove(&place),
        };
    }
    original!(3, (usize, *mut c_void, *const D3D12_RENDER_TARGET_VIEW_DESC, usize) -> (), (device, resource, desc, place))
}

/// How far apart such views are in a row of them.
pub fn target_step() -> usize {
    TARGET_STEP.load(Relaxed)
}

/// What is drawn into through a view.
pub fn target(place: usize) -> Option<Target> {
    lock(&TARGETS).get(&place).copied()
}

unsafe extern "system" fn copy(device: usize, count: u32, to: usize, from: usize, kind: i32) {
    if kind == 0 {
        rays::written(to);
        if count == 1 && WATCHING.load(Relaxed) != 0 {
            if let Some(copies) = watched() {
                lock(copies).push((to, from));
            }
        }
    }
    if kind == D3D12_DESCRIPTOR_HEAP_TYPE_RTV.0 && count == 1 {
        let mut targets = lock(&TARGETS);
        match targets.get(&from).copied() {
            Some(t) => targets.insert(to, t),
            None => targets.remove(&to),
        };
    }
    original!(2, (usize, u32, usize, usize, i32) -> (), (device, count, to, from, kind))
}

/// What this thread has copied since it is watched.
#[inline]
fn watched() -> Option<&'static Mutex<Vec<(usize, usize)>>> {
    // SAFETY: a plain call.
    let thread = unsafe { GetCurrentThreadId() };
    WATCHED.iter().find(|w| w.0.load(Relaxed) == thread).map(|w| &w.1)
}

/// From here on this thread's copies are written down, or no longer.
#[inline]
pub fn watch(on: bool) {
    if !on && WATCHING.load(Relaxed) == 0 {
        return;
    }
    // SAFETY: a plain call.
    let thread = unsafe { GetCurrentThreadId() };
    let mine = WATCHED.iter().find(|w| w.0.load(Relaxed) == thread);
    match (on, mine) {
        (true, Some(w)) => lock(&w.1).clear(),
        (true, None) => {
            if let Some(w) = WATCHED.iter().find(|w| w.0.compare_exchange(0, thread, Relaxed, Relaxed).is_ok()) {
                lock(&w.1).clear();
                WATCHING.fetch_add(1, Relaxed);
            }
        }
        (false, Some(w)) => {
            w.0.store(0, Relaxed);
            WATCHING.fetch_sub(1, Relaxed);
        }
        (false, None) => {}
    }
}

/// The texture that is bound to register `t` of the pixel shader. Only one that is drawn into, and that was bound since the
/// pipeline was set.
pub fn bound(list: usize, register: u32) -> Option<ID3D12Resource> {
    // SAFETY: the state of the list this thread records; a texture that is bound is alive.
    unsafe {
        let side = &(*lists::state(list)).sides[GRAPHICS];
        let place = lock(&ROOTS).get(&side.root)?.place(D3D12_SHADER_VISIBILITY_PIXEL.0 as u32, 't', register)?;
        let Place::Table { parameter, offset } = place else { return None };
        let heap = lists::heap(list, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)?;
        let mut device: Option<ID3D12Device> = None;
        heap.GetDevice(&mut device).ok()?;
        let step = device?.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
        let from_start = side.value(parameter)?.checked_sub(heap.GetGPUDescriptorHandleForHeapStart().ptr)? as usize;
        let place = heap.GetCPUDescriptorHandleForHeapStart().ptr + from_start + offset as usize * step;
        let source = lock(watched()?).iter().rev().find(|(to, _)| *to == place)?.1;
        let raw = *lock(&VIEWS).get(&source)? as *mut c_void;
        ID3D12Resource::from_raw_borrowed(&raw).cloned()
    }
}
