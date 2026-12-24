//! The ride: the character glides over the ground along fixed points at a fixed speed, the camera behind it. Every run
//! loads the same places in the same order, which nobody playing by hand could repeat.
use std::sync::Mutex;

use eldenring::{
    cs::{CSHavokMan, WorldChrMan, WorldChrManDbgFlags},
    position::{HavokPosition, PositionDelta},
};
use elden_common::log;
use fromsoftware_shared::FromStatic;

/// Edge length of a map tile in metres.
const TILE: f64 = 256.0;
/// What a ray from above stops at: the ground and what stands on it.
const GROUND: u32 = 0x0200_0058;

pub struct Ride {
    points: Vec<[f64; 2]>,
    next: usize,
    speed: f64,
    pub distance: f64,
    heading: Option<f32>,
    /// The place in the last frame, how long it has hardly changed, and how often START was pressed for that.
    last: [f64; 2],
    still: f64,
    presses: u32,
}

static RIDE: Mutex<Option<Ride>> = Mutex::new(None);

/// Points as `TILEX,TILEZ,X,Z`: the tile's numbers and metres from its middle.
pub fn start(speed: f64, points: &[&str]) -> Result<(), String> {
    let points: Option<Vec<[f64; 2]>> = points
        .iter()
        .map(|p| {
            let n: Vec<f64> = p.split(',').filter_map(|v| v.parse().ok()).collect();
            let [tx, tz, x, z] = n[..] else { return None };
            Some([tx * TILE + x, tz * TILE + z])
        })
        .collect();
    let points = points.filter(|p| !p.is_empty()).ok_or("points are TILEX,TILEZ,X,Z")?;
    *RIDE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Ride { points, next: 0, speed, distance: 0.0, heading: None, last: [0.0; 2], still: 0.0, presses: 0 });
    Ok(())
}

pub fn stop() {
    *RIDE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// How far the ride has come, or nothing when it is over.
pub fn distance() -> Option<f64> {
    RIDE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|r| r.distance)
}

/// Every frame before the characters move.
pub fn frame(dt: f32) {
    let mut guard = RIDE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(ride) = guard.as_mut() else { return };
    let over = match step(ride, f64::from(dt).min(0.1)) {
        Ok(over) => over,
        Err(e) => {
            log!("the ride ended: {e}");
            true
        }
    };
    if over {
        *guard = None;
    }
}

fn step(ride: &mut Ride, dt: f64) -> Result<bool, String> {
    // SAFETY: on the game's main thread.
    unsafe {
        if let Ok(flags) = WorldChrManDbgFlags::instance_mut() {
            flags.player_no_dead = true;
            flags.all_no_hit = true;
        }
    }
    // SAFETY: as above.
    let world = unsafe { WorldChrMan::instance_mut() }.map_err(|e| e.to_string())?;
    let player = world.main_player.as_mut().ok_or("no player")?;
    let block = player.current_block_id;
    if !block.is_overworld() {
        return Err(format!("{block} is not in the open world"));
    }
    let local = player.block_position;
    let here = [f64::from(block.block()) * TILE + f64::from(local.x), f64::from(block.region()) * TILE + f64::from(local.z)];
    let to = ride.points[ride.next];
    let (dx, dz) = (to[0] - here[0], to[1] - here[1]);
    let left = dx.hypot(dz);
    let length = (ride.speed * dt).min(left);
    if left < 2.0 {
        ride.next += 1;
        return Ok(ride.next == ride.points.len());
    }
    let (mx, mz) = ((dx / left * length) as f32, (dz / left * length) as f32);

    // A window about something new stops the world, and START closes it.
    let moved = (here[0] - ride.last[0]).hypot(here[1] - ride.last[1]);
    ride.last = here;
    ride.still = if moved > length * 0.2 { 0.0 } else { ride.still + dt };
    if ride.still > 1.5 {
        if ride.presses == 12 {
            return Err("nothing moves any more".into());
        }
        let start = crate::pad::parse(&["START"]).ok_or("no START")?;
        crate::pad::hold(start, Some(std::time::Duration::from_millis(120)));
        ride.still = 0.0;
        ride.presses += 1;
        log!("the ride stands still, pressing START");
    }
    ride.distance += moved.min(length * 2.0);

    // Turn at most 90 degrees a second, as a rider would.
    let aim = (dx as f32).atan2(dz as f32);
    let heading = ride.heading.get_or_insert(aim);
    let turn = (aim - *heading + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
    *heading += turn.clamp(-1.57 * dt as f32, 1.57 * dt as f32);
    let heading = *heading;

    let now = player.chr_ins.modules.physics.position;
    let mut target = HavokPosition(now.0 + mx, now.1, now.2 + mz, now.3);
    // SAFETY: as above.
    if let Ok(havok) = unsafe { CSHavokMan::instance() } {
        let from = |up: f32| HavokPosition(target.0, target.1 + up, target.2, 0.0);
        let hit = [4.0f32, 60.0].into_iter().find_map(|up| havok.phys_world.cast_ray(GROUND, &from(up), PositionDelta(0.0, -up - 150.0, 0.0), player));
        if let Some(ground) = hit {
            let height = ground.1 + 1.0;
            // Over edges and stones without jumps, but never below the ground.
            target.1 = (now.1 + (height - now.1) * (dt as f32 * 8.0).min(1.0)).max(ground.1 + 0.2);
        }
    }
    player.chr_ins.chr_flags1c4.set_no_gravity(true);
    player.chr_ins.modules.fall.fall_timer = 0.0;
    let physics = &mut player.chr_ins.modules.physics;
    physics.position = target;
    physics.chr_proxy_pos_update_requested = true;

    let back = 5.0;
    crate::world::aim_camera(crate::world::look(
        target.0 - heading.sin() * back,
        target.1 + 2.6,
        target.2 - heading.cos() * back,
        heading,
        -0.12,
    ));
    Ok(false)
}
