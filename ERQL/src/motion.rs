//! How far each pixel moved, for what the game doesn't tell: plants, animals, enemies, everything but the player. Their
//! shaders write it into one more target behind those of the game (see `shaders`), and before the antialiasing that is put
//! together with what the game knows itself.
use std::sync::{
    Mutex, MutexGuard,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed},
};

use elden_common::log;
use windows::{
    Win32::Graphics::{Direct3D12::*, Dxgi::Common::*},
    core::Interface,
};

use crate::{
    antialiasing,
    gpu::{self, Gpu},
    shaders, textures,
};

/// The targets that the game draws the surfaces of the world into, all at once.
pub const TARGETS: [DXGI_FORMAT; 5] = [
    DXGI_FORMAT_R10G10B10A2_UNORM,
    DXGI_FORMAT_R8G8B8A8_UNORM,
    DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
    DXGI_FORMAT_R8G8_UNORM,
    DXGI_FORMAT_R16G16B16A16_FLOAT,
];
const FORMAT: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;

static MERGE: &[u8] = include_bytes!("../shaders/bin/merge.cs.dxil");

/// The same as a list for a pipeline, with or without the own one behind them.
pub fn formats(own: bool) -> [DXGI_FORMAT; 8] {
    let mut all = [DXGI_FORMAT_UNKNOWN; 8];
    all[..TARGETS.len()].copy_from_slice(&TARGETS);
    if own {
        all[TARGETS.len()] = FORMAT;
    }
    all
}

/// Whether the changed shaders are used in this frame.
static ACTIVE: AtomicBool = AtomicBool::new(false);

#[inline]
pub fn active() -> bool {
    ACTIVE.load(Relaxed)
}

pub fn set_active(on: bool) {
    if ACTIVE.swap(on, Relaxed) != on {
        log!("own motion: {} ({} pipelines)", if on { "on" } else { "off" }, shaders::CHANGED.load(Relaxed));
    }
}

struct Target {
    texture: ID3D12Resource,
    views: ID3D12DescriptorHeap,
    size: [u32; 2],
}

static TARGET: Mutex<Option<Target>> = Mutex::new(None);

fn lock() -> MutexGuard<'static, Option<Target>> {
    TARGET.lock().unwrap_or_else(|e| e.into_inner())
}

fn make(size: [u32; 2]) -> windows::core::Result<Target> {
    let device = antialiasing::device().ok_or_else(windows::core::Error::empty)?;
    let mut texture = None;
    // SAFETY: complete descriptions.
    unsafe {
        device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: size[0] as u64,
                Height: size[1],
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: FORMAT,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            },
            D3D12_RESOURCE_STATE_RENDER_TARGET,
            Some(&D3D12_CLEAR_VALUE { Format: FORMAT, ..Default::default() }),
            &mut texture,
        )?;
        let texture: ID3D12Resource = texture.ok_or_else(windows::core::Error::empty)?;
        let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
            NumDescriptors: 1,
            ..Default::default()
        })?;
        device.CreateRenderTargetView(&texture, None, views.GetCPUDescriptorHandleForHeapStart());
        Ok(Target { texture, views, size })
    }
}

/// What the surfaces of the world were drawn into last, and the frame of that.
static SURFACES: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];
static DRAWN: AtomicU64 = AtomicU64::new(0);

/// Whether the game draws its world, and not only menus.
pub fn drawn() -> bool {
    gpu::FRAME.load(Relaxed) <= DRAWN.load(Relaxed) + 2
}

pub fn surfaces() -> [Option<ID3D12Resource>; 5] {
    let fresh = drawn();
    std::array::from_fn(|i| {
        let raw = if fresh { SURFACES[i].load(Relaxed) as *mut std::ffi::c_void } else { std::ptr::null_mut() };
        // SAFETY: the game has just drawn into these, and it doesn't delete anything until the card is through with it.
        unsafe { ID3D12Resource::from_raw_borrowed(&raw).cloned() }
    })
}

/// The own target, which is always in the state for drawing between two uses.
pub fn target(size: [u32; 2]) -> Option<ID3D12Resource> {
    lock().as_ref().filter(|t| t.size == size && active()).map(|t| t.texture.clone())
}

/// The game sets these targets. If they are the ones for surfaces, the own one goes behind them.
pub fn extended(targets: [usize; 5]) -> Option<[usize; 6]> {
    let views = targets.map(textures::target);
    let size = views[0]?.size;
    if views.iter().zip(TARGETS).any(|(v, f)| v.is_none_or(|v| v.format != f || v.size != size)) {
        return None;
    }
    for (place, view) in SURFACES.iter().zip(&views) {
        place.store(view.map_or(0, |v| v.resource), Relaxed);
    }
    DRAWN.store(gpu::FRAME.load(Relaxed), Relaxed);
    if !active() {
        return None;
    }
    let mut own = lock();
    if own.as_ref().is_none_or(|t| t.size != size) {
        match make(size) {
            // The card may still be using the old one. This happens once per change of the resolution, so it just stays.
            Ok(new) => std::mem::forget(own.replace(new)),
            Err(e) => {
                log!("no target for motion: {e}");
                ACTIVE.store(false, Relaxed);
                return None;
            }
        }
    }
    // SAFETY: a plain call.
    let place = unsafe { own.as_ref()?.views.GetCPUDescriptorHandleForHeapStart() }.ptr;
    let [a, b, c, d, e] = targets;
    Some([a, b, c, d, e, place])
}

/// Puts the game's motion and the own one together into `result`, and empties the target for the next frame. `result` has
/// to be in the state for writing. The scene takes up `part` of the textures.
pub fn merge(
    gpu: &mut Gpu,
    list: &ID3D12GraphicsCommandList,
    [depth, game, result]: [&ID3D12Resource; 3],
    [size, part]: [[u32; 2]; 2],
    [near, far]: [f32; 2],
) -> Result<(), String> {
    let own = lock();
    let own = own.as_ref().filter(|t| t.size == size).ok_or("there is no target for motion")?;
    const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    const DRAW: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_RENDER_TARGET;
    // SAFETY: live textures on an open list; the target is in the state for drawing between two calls.
    unsafe {
        list.ResourceBarrier(&[gpu::transition(&own.texture, DRAW, READ)]);
        let numbers = [f32::from_bits(part[0]), f32::from_bits(part[1]), near, far, size[0] as f32 / size[1] as f32];
        let groups = part.map(|s| s.div_ceil(8));
        let done = gpu.compute(list, MERGE, groups, &[game, &own.texture, depth], &[result], &numbers);
        list.ResourceBarrier(&[gpu::transition(&own.texture, READ, DRAW)]);
        list.ClearRenderTargetView(own.views.GetCPUDescriptorHandleForHeapStart(), &[0.0; 4], None);
        done.map_err(gpu::text)
    }
}
