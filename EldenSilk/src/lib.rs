//! Elden Ring DLL mod for Mod Engine 3 and Elden Mod Loader: a smoother game. It finds slow parts of the game's engine by the
//! names of their classes and by their code, and does the same work in less time.
#![allow(non_snake_case)]

mod bundles;
mod copies;
mod devices;
mod files;
mod frames;
mod heap;
mod limit;
mod loading;
mod locks;
mod params;
mod pipelines;
mod settings;
mod shelter;
mod shift;
mod solid;
#[cfg(feature = "rig")]
mod stats;
mod tufts;
mod types;
mod uploads;

use std::{ffi::c_void, panic};

use elden_common::{log, log as logging, module, patience};
use windows::Win32::{
    Foundation::HMODULE,
    System::Threading::{ABOVE_NORMAL_PRIORITY_CLASS, GetCurrentProcess, SetPriorityClass},
};

const DLL_PROCESS_ATTACH: u32 = 1;

/// The game before other programs, but not before the system's own work.
fn priority() {
    if settings::PRIORITY.on() {
        // SAFETY: plain calls.
        let _ = unsafe { SetPriorityClass(GetCurrentProcess(), ABOVE_NORMAL_PRIORITY_CLASS) };
    }
}

/// # Safety
/// Only the Windows loader calls this.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(_module: HMODULE, reason: u32, _reserved: *mut c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        let path = module::own_path();
        logging::init(&path.with_file_name("EldenSilk.log"));
        panic::set_hook(Box::new(|info| log!("error: {info}")));
        log!("EldenSilk {}", env!("CARGO_PKG_VERSION"));
        // Before the game's own code runs, so that it finds everything replaced from the start.
        settings::CONFIG.start(path.with_extension("toml"));
        patience::have();
        locks::start();
        heap::start();
        types::start();
        frames::start();
        params::start();
        shift::start();
        solid::start();
        copies::start();
        shelter::start();
        tufts::start();
        files::start();
        bundles::start();
        loading::start();
        limit::start();
        devices::start();
        priority();
        uploads::start();
        pipelines::start();
        #[cfg(feature = "rig")]
        std::thread::spawn(stats::follow);
    }
    1
}
