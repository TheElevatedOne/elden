//! Textures are read a little finer than the game does it. Its samplers choose the detail for a picture without
//! antialiasing over time. FSR sees several points of each pixel and can show more than that, so with it the finer steps of
//! the textures are used.
use std::{
    collections::HashMap,
    ffi::c_void,
    mem::transmute,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed},
    },
};

use elden_common::{hook, log};
use windows::{Win32::Graphics::Direct3D12::*, core::Interface};

/// The game's samplers for materials, by their place in its private heap. It copies them from there for every draw.
static KNOWN: LazyLock<Mutex<HashMap<usize, D3D12_SAMPLER_DESC>>> = LazyLock::new(Default::default);
static SHIFT: AtomicU32 = AtomicU32::new(0);
static CREATE: AtomicUsize = AtomicUsize::new(0);

type CreateFn = unsafe extern "system" fn(usize, *const D3D12_SAMPLER_DESC, usize);

/// # Safety
/// The game's device, before it is used for anything.
pub unsafe fn follow(device: &ID3D12Device) {
    // SAFETY: the index is that of ID3D12Device::CreateSampler.
    unsafe {
        let object = device.as_raw() as *const c_void;
        CREATE.store(object.cast::<*const usize>().read().add(22).read(), Relaxed);
        hook::method(object, 22, create as *const () as usize);
    }
}

/// Materials repeat or are seen from flat angles, and have smaller versions. Effects over the whole screen, menus and
/// shadows use others.
fn for_materials(desc: &D3D12_SAMPLER_DESC) -> bool {
    let kind = desc.Filter.0;
    let compares = kind & 0x80 != 0;
    let anisotropic = kind & 0x55 == 0x55 || kind & 0x54 == 0x54;
    let repeats = desc.AddressU == D3D12_TEXTURE_ADDRESS_MODE_WRAP || desc.AddressV == D3D12_TEXTURE_ADDRESS_MODE_WRAP;
    desc.MaxLOD > 0.0 && !compares && (anisotropic || repeats)
}

fn write(device: usize, desc: &D3D12_SAMPLER_DESC, place: usize) {
    let mut desc = *desc;
    desc.MipLODBias += f32::from_bits(SHIFT.load(Relaxed));
    // SAFETY: filled with the original before the detour went in; a complete description and a place of the game.
    unsafe {
        let original: CreateFn = transmute(CREATE.load(Relaxed));
        original(device, &desc, place);
    }
}

unsafe extern "system" fn create(device: usize, desc: *const D3D12_SAMPLER_DESC, place: usize) {
    // SAFETY: the game's description.
    let desc = unsafe { *desc };
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if for_materials(&desc) {
        known.insert(place, desc);
        drop(known);
        return write(device, &desc, place);
    }
    known.remove(&place);
    drop(known);
    // SAFETY: as in `write`.
    unsafe {
        let original: CreateFn = transmute(CREATE.load(Relaxed));
        original(device, &desc, place);
    }
}

/// Shifts the choice by this many steps; below 0 is finer.
pub fn shift(device: &ID3D12Device, steps: f32) {
    if SHIFT.swap(steps.to_bits(), Relaxed) == steps.to_bits() {
        return;
    }
    let known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    for (place, desc) in known.iter() {
        write(device.as_raw() as usize, desc, *place);
    }
    log!("textures: {steps:+.2} steps on {} samplers", known.len());
}
