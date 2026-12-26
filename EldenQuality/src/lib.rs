//! Elden Ring DLL mod for Mod Engine 3 and Elden Mod Loader: a better picture. It finds the steps of the game's frame by the
//! names of their shaders and does some of them better.
#![allow(non_snake_case)]

mod afterlife;
mod animation;
mod antialiasing;
#[cfg(feature = "rig")]
mod check;
mod card;
mod characters;
mod compiler;
mod distance;
mod empty;
#[path = "fsr/ffx.rs"]
mod ffx;
mod generation;
mod gpu;
mod jitter;
mod land;
mod lens;
mod lists;
mod motion;
#[cfg(feature = "rig")]
mod order;
mod passes;
mod quality;
mod rays;
#[cfg(feature = "rig")]
mod rules;
mod resolution;
mod samplers;
mod screen;
mod settings;
mod shaders;
mod textures;
mod trees;

use std::{ffi::c_void, panic, sync::atomic::Ordering::Relaxed};

use elden_common::{
    d3d12::{self, Choice},
    log, log as logging, module,
};
use windows::Win32::{
    Foundation::HMODULE,
    Graphics::{
        Direct3D12::{ID3D12CommandQueue, ID3D12Device},
        Dxgi::{IDXGIFactory2, IDXGISwapChain3},
    },
};

const DLL_PROCESS_ATTACH: u32 = 1;

/// # Safety
/// Only the Windows loader calls this.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(_module: HMODULE, reason: u32, _reserved: *mut c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        let path = module::own_path();
        logging::init(&path.with_file_name("EldenQuality.log"));
        panic::set_hook(Box::new(|info| log!("error: {info}")));
        log!("EldenQuality {}", env!("CARGO_PKG_VERSION"));
        // Before the game makes its device, which it does soon after its start.
        if !d3d12::listen(&Quality) {
            log!("the game doesn't use Direct3D 12 in the expected way, nothing is changed");
        }
        std::thread::spawn(move || {
            settings::CONFIG.start(path.with_extension("toml"));
            elden_common::patience::have();
            jitter::follow();
            resolution::follow();
            trees::follow();
            characters::follow();
            lens::follow();
            quality::follow();
            land::follow();
            distance::follow();
            rays::follow();
        });
    }
    1
}

struct Quality;

impl d3d12::Listener for Quality {
    fn device(&self, device: &ID3D12Device) {
        use std::sync::atomic::AtomicBool;
        static DONE: AtomicBool = AtomicBool::new(false);
        // The game makes a few devices to see what the card can do. They all share the functions.
        if !DONE.swap(true, Relaxed) {
            // SAFETY: a device that was just made.
            unsafe {
                textures::follow(device);
                passes::follow(device);
                samplers::follow(device);
            }
            lists::follow(device);
        }
        antialiasing::start(device);
    }

    fn choose(&self, factory: &IDXGIFactory2, chain: &IDXGISwapChain3, queue: &ID3D12CommandQueue) -> Choice {
        if d3d12::is_helper(chain) {
            return Choice::Ignore;
        }
        screen::replace(factory, chain, queue).map_or(Choice::Follow, Choice::Replace)
    }

    // Only if the swap chain wasn't replaced.
    fn before_present(&self, _: &IDXGISwapChain3) {
        antialiasing::next_frame();
    }
}

/// EldenSilk asks this before it leaves out the parts of the sun's shadow maps that the camera doesn't see: rays look there too.
#[unsafe(no_mangle)]
pub extern "C" fn EldenQuality_NeedsWholeShadows() -> i32 {
    i32::from(rays::need_shadow_maps() && settings::test(17, 0.0) == 0.0)
}
