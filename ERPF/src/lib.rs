//! Elden Ring DLL mod for Mod Engine 3 and Elden Mod Loader: a Mod Options page in the game's own System menu that edits
//! the settings of every loaded mod. Mods that export `ERPF_OnConfigChanged` apply changes while the game runs;
//! see `include/ERPF.h`. The rows themselves come from ERNativeUI.
#![allow(non_snake_case)]

mod erui;
mod menu;
mod mods;

use std::{ffi::c_void, fs, panic};

use elden_common::{log, log as logging, module};
use windows::Win32::Foundation::HMODULE;

const DLL_PROCESS_ATTACH: u32 = 1;

/// # Safety
/// Only the Windows loader calls this.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(module: HMODULE, reason: u32, _reserved: *mut c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        // Handles aren't Send, so it crosses the thread as a number.
        let module = module.0 as usize;
        std::thread::spawn(move || run(module));
    }
    1
}

fn run(module: usize) {
    let path = module::own_path();
    logging::init(&path.with_file_name("ERPF.log"));
    panic::set_hook(Box::new(|info| log!("error: {info}")));
    log!("ERPF {}", env!("CARGO_PKG_VERSION"));
    let left_out = left_out(&path.with_extension("txt"));
    // Now for the mods that are loaded already, and once more after ERNativeUI has answered for those that come later.
    let early = mods::find(&left_out);
    let late = mods::not_loaded();
    let find = move |until| mods::with_late(early, late, left_out, until);
    if let Err(e) = menu::run(module, find) {
        log!("error: {e}");
    }
}

/// `ERPF.txt` next to the DLL: names of mods that get no page, one per line. It doesn't have to exist.
fn left_out(path: &std::path::Path) -> Vec<String> {
    let text = fs::read_to_string(path).unwrap_or_default();
    text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(|l| l.trim_end_matches(".dll").to_owned()).collect()
}
