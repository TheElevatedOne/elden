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

use std::{
    ffi::c_void,
    panic,
    sync::{Mutex, OnceLock},
};

use elden_common::{config, log, log as logging, module, patience};
use windows::Win32::{
    Foundation::HMODULE,
    System::Threading::{
        ABOVE_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetPriorityClass, PROCESS_CREATION_FLAGS, SetPriorityClass,
    },
};

const DLL_PROCESS_ATTACH: u32 = 1;

/// The game before other programs, but not before the system's own work. What it had before comes back when this is off.
fn priority() {
    static BEFORE: OnceLock<PROCESS_CREATION_FLAGS> = OnceLock::new();
    // SAFETY: plain calls.
    unsafe {
        let game = GetCurrentProcess();
        if settings::PRIORITY.on() {
            BEFORE.get_or_init(|| PROCESS_CREATION_FLAGS(GetPriorityClass(game)));
            let _ = SetPriorityClass(game, ABOVE_NORMAL_PRIORITY_CLASS);
        } else if let Some(before) = BEFORE.get() {
            let _ = SetPriorityClass(game, *before);
        }
    }
}

/// Everything that has to be changed in the game for a setting to work. All other parts look at their setting whenever they run.
fn apply() {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _one = ONE_AT_A_TIME.lock();
    locks::apply();
    heap::apply();
    types::apply();
    frames::apply();
    priority();
}

/// # Safety
/// Only the Windows loader calls this.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(_module: HMODULE, reason: u32, _reserved: *mut c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        let path = module::own_path();
        logging::init(&path.with_file_name("ERSF.log"));
        panic::set_hook(Box::new(|info| log!("error: {info}")));
        log!("ERSF {}", env!("CARGO_PKG_VERSION"));
        // Before the game's own code runs, so that it finds everything replaced from the start.
        settings::CONFIG.start(path.with_extension("toml"));
        patience::have();
        apply();
        config::after_changes(apply);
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
        uploads::start();
        pipelines::start();
        #[cfg(feature = "rig")]
        std::thread::spawn(stats::follow);
    }
    1
}
