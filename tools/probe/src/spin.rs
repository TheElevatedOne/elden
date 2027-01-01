//! `spin TURNS SECONDS [BACK] [UP] [TILT]`: turns the camera around the character, as often per second as a mouse can, or to
//! another place around it in every frame with 0 turns. So everything around comes into the picture at once, which nobody who
//! walks gets to see. Counts what the frames took meanwhile. `near BACK UP YAW [PITCH]` holds it still there, `near` ends that.
use std::{sync::Mutex, time::Instant};

use eldenring::cs::WorldChrMan;
use fromsoftware_shared::FromStatic;

pub enum Turn {
    Around { turns: f32, tilt: f32 },
    Still { yaw: f32, pitch: f32 },
}

struct Spin {
    begin: Instant,
    turn: Turn,
    back: f32,
    up: f32,
    frames: u32,
}

static SPIN: Mutex<Option<Spin>> = Mutex::new(None);

fn lock() -> std::sync::MutexGuard<'static, Option<Spin>> {
    SPIN.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn start(turn: Turn, back: f32, up: f32) {
    *lock() = Some(Spin { begin: Instant::now(), turn, back, up, frames: 0 });
}

pub fn stop() -> u32 {
    lock().take().map_or(0, |s| s.frames)
}

/// The camera's rows for this frame, on the game's main thread.
pub fn rows() -> Option<[[f32; 4]; 4]> {
    let mut guard = lock();
    let spin = guard.as_mut()?;
    spin.frames += 1;
    // SAFETY: on the game's main thread.
    let world = unsafe { WorldChrMan::instance() }.ok()?;
    let at = world.main_player.as_ref()?.chr_ins.modules.physics.position;
    let t = spin.begin.elapsed().as_secs_f32();
    let (yaw, pitch) = match spin.turn {
        Turn::Around { turns: 0.0, .. } => ((spin.frames.wrapping_mul(0x9E37_79B9) >> 8) as f32, -0.12),
        Turn::Around { turns, tilt } => (t * turns * std::f32::consts::TAU, -0.12 + tilt * (t * 2.3).sin()),
        Turn::Still { yaw, pitch } => (yaw, pitch),
    };
    let yaw = yaw.rem_euclid(std::f32::consts::TAU);
    Some(crate::world::look(at.0 - yaw.sin() * spin.back, at.1 + spin.up, at.2 - yaw.cos() * spin.back, yaw, pitch))
}
