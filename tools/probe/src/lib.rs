//! Drives the hidden test game (tools/run.sh): loads the save, travels, sets time and weather, plays a controller and
//! measures. Commands come as a file from the host, answers go to another one. Never installed.
#![allow(non_snake_case)]

mod animation;
mod bench;
mod capture;
mod crash;
mod crumbs;
mod fills;
mod distances;
mod comings;
mod early;
mod states;
mod engine;
mod garbage;
mod gpu;
mod io;
mod join;
mod pad;
mod lazy;
mod lights;
mod materials;
mod merge;
mod names;
mod passtime;
mod plug;
mod pool;
mod quality;
mod ride;
mod tasks;
mod shadowmask;
mod slow;
mod spin;
mod stand;
mod watch;
mod world;

use std::{ffi::c_void, panic};

use elden_common::{d3d12, game, log, log as logging, module};
use eldenring::cs::CSTaskGroupIndex;
use windows::Win32::Foundation::HMODULE;

/// # Safety
/// Only the Windows loader calls this.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(_module: HMODULE, reason: u32, _reserved: *mut c_void) -> i32 {
    if reason == 1 {
        elden_common::time::since_start();
        engine::watch();
        crash::watch();
        let listening = d3d12::listen(&gpu::GPU);
        let pads = pad::install();
        std::thread::spawn(move || run(listening, pads));
    }
    1
}

fn run(listening: bool, pads: bool) {
    logging::init(&module::own_path().with_file_name("probe.log"));
    panic::set_hook(Box::new(|info| {
        log!("panic: {info}");
        logging::flush();
    }));
    log!("probe: Direct3D {listening}, controller {pads}, exe {:x}", module::game().timestamp);
    let Some(tasks) = game::wait_for_tasks() else { return };
    log!("the game's task system is there");
    game::on_frame(tasks, CSTaskGroupIndex::FrameBegin, bench::frame_begin);
    game::on_frame(tasks, CSTaskGroupIndex::GameMan, io::run_waiting);
    game::on_frame(tasks, CSTaskGroupIndex::ChrIns_PreBehavior, ride::frame);
    game::on_frame(tasks, CSTaskGroupIndex::DrawParamUpdate, world::hold_camera);
    io::serve();
}
