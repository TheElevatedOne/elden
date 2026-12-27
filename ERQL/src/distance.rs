//! How far away things are drawn, and from where on with less detail: numbers in the game's own tables, with a row for
//! each kind of object and of grass.
use std::{
    mem::transmute,
    sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed},
};

use elden_common::{
    config, game, hook, log, module,
    numbers::{Numbers, longer},
    pattern,
};
use eldenring::{
    cs::{
        CSTaskGroupIndex, GrassLodRangeParam, LoadBalancerNewDrawDistScaleParam_win64, PartsDrawParam, SoloParam,
        SoloParamRepository,
    },
    param::ParamDef,
};
use fromsoftware_shared::FromStatic;

use crate::{
    animation::Limits,
    settings::{DRAW_DISTANCE, GRASS, OBJECTS, SHADOW_DISTANCE, STEADY},
};

/// From here on a distance means "never": the game uses 9998, 9999 and 99999, and 999 for grass.
const NEVER: f32 = 9000.0;
const GRASS_NEVER: f32 = 900.0;

/// How often the tables are looked at, in frames. The game may load them again.
const EVERY: u32 = 30;

pub fn follow() {
    far_shadows();
    grass_store();
    let Some(tasks) = game::wait_for_tasks() else { return };
    let (mut tables, mut limits, mut tufts) = (Tables::new(), Limits::new(), Tufts::find());
    let (mut frame, mut seen, mut stopped) = (0u32, 0, false);
    game::on_frame(tasks, CSTaskGroupIndex::FrameBegin, move |_| {
        frame = frame.wrapping_add(1);
        let changed = seen != config::generation();
        if !(changed || frame % EVERY == 0) {
            return;
        }
        seen = config::generation();
        limits.update();
        tufts.update();
        if stopped {
            return;
        }
        // SAFETY: on the game's main thread, which is the one that loads the tables.
        let Ok(repository) = (unsafe { SoloParamRepository::instance_mut() }) else { return };
        match ready(repository) {
            Ok(true) => tables.update(repository),
            Ok(false) => {}
            Err(name) => {
                log!("distance: {name} isn't where it is expected, distances stay as they are");
                stopped = true;
            }
        }
    });
}

/// The game keeps the grass of the land around the player in a store of its own. Three numbers of it are made for the
/// game's own distances, and with grass that grows further away whole patches of it were missing while the player moved:
/// - four workers load two clusters each in a frame, which is too slow for the larger ground;
/// - the store may hold 12 MB, then it only lets go of clusters and hands out no new ones;
/// - a frame draws 163,840 tufts at most, and a cluster that doesn't fit into what is left isn't drawn (`Tufts` below).
/// All three grow with the ground that the grass stands on, which is the square of how much further it grows.
static STORE: AtomicUsize = AtomicUsize::new(0);
/// The room that the game gave its store, and what stands there now. The same for the clusters per worker.
static ROOM: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static LOADS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
type StoreFn = unsafe extern "system" fn(usize, usize);

/// Rooms and numbers of clusters that can't be the game's: then these aren't the numbers, as after an update of the game,
/// and they stay as they are.
const ROOMS: std::ops::RangeInclusive<u64> = 1 << 20..=1 << 30;
const CLUSTERS: std::ops::RangeInclusive<u32> = 1..=64;
/// Where the manager of the grass keeps its store, and the clusters per worker for its two states.
const STORE_AT: usize = 0x5e8;
const LOADS_AT: usize = 0x6a8;

fn more_room(own: u64, scale: f32) -> u64 {
    if !ROOMS.contains(&own) || scale <= 1.0 {
        return own;
    }
    ((own as f64 * f64::from(scale) * f64::from(scale)) as u64).min(*ROOMS.end())
}

fn more_loads(own: u32, scale: f32) -> u32 {
    if !CLUSTERS.contains(&own) || scale <= 1.0 {
        return own;
    }
    ((f64::from(own) * f64::from(scale) * f64::from(scale)).ceil() as u32).min(*CLUSTERS.end())
}

/// Once a frame, before the store hands out the grass that this frame asks for.
unsafe extern "system" fn on_store(store: usize, wanted: usize) {
    let grass = GRASS.get();
    // SAFETY: the room is the store's eighth number, as the function this stands before reads it. Its first is the
    // manager, and only if the store lies in it where it does in this version of the game are the clusters looked at.
    // Then the original with its own arguments.
    unsafe {
        let room = (store + 0x38) as *mut u64;
        let now = room.read();
        if now != ROOM[1].load(Relaxed) {
            ROOM[0].store(now, Relaxed);
        }
        let own = ROOM[0].load(Relaxed);
        let ours = more_room(own, grass);
        if now != ours {
            room.write(ours);
        }
        if ROOM[1].swap(ours, Relaxed) != ours && ours != own {
            log!("grass: its store may hold {} MB (the game's own: {} MB)", ours >> 20, own >> 20);
        }

        let manager = (store as *const usize).read();
        if manager.wrapping_add(STORE_AT) == store {
            let loads = (manager + LOADS_AT) as *mut [u32; 2];
            let [now, other] = loads.read();
            if now == other {
                if now != LOADS[1].load(Relaxed) {
                    LOADS[0].store(now, Relaxed);
                }
                let own = LOADS[0].load(Relaxed);
                let ours = more_loads(own, grass);
                if now != ours {
                    loads.write([ours; 2]);
                }
                if LOADS[1].swap(ours, Relaxed) != ours && ours != own {
                    log!("grass: four workers load {ours} clusters each in a frame (the game's own: {own})");
                }
            }
        }
        transmute::<usize, StoreFn>(STORE.load(Relaxed))(store, wanted)
    }
}

fn grass_store() {
    let Some(target) = pattern::find_function("the store of the grass", "48 83 EC 58 4C 8B 41 10 4C 8D 79 08 4C 8B CA") else { return };
    // SAFETY: the function that the pattern belongs to, with its signature.
    if let Err(e) = unsafe { hook::function_into(target, on_store as *const () as usize, &STORE) } {
        log!("the store of the grass: {e}");
    }
}

/// The most tufts of grass that the game draws in one frame. A cluster that doesn't fit into what is left of that number
/// isn't drawn at all, so with grass that grows further away whole patches of it were missing while the player moved.
struct Tufts {
    /// Where the game keeps the number, if the code that tests it was found.
    most: Option<usize>,
    numbers: Numbers<i32>,
}

/// The number for grass that grows `scale` times as far: the ground it stands on grows with the square of that. 0 means
/// that there is no limit, which stays.
fn more_tufts(most: i32, scale: f32) -> i32 {
    if most <= 0 || scale <= 1.0 {
        return most;
    }
    let more = f64::from(most) * f64::from(scale) * f64::from(scale);
    more.min(f64::from(i32::MAX)).round() as i32
}

impl Tufts {
    /// By the test itself: no limit if the number is 0, else the cluster's tufts against what is left.
    fn find() -> Self {
        const TEST: &str = "83 C0 FE 83 F8 2A 76 ?? 83 3D ?? ?? ?? ?? 00 76 ?? 8B 4F 4C 8B 05 ?? ?? ?? ?? 3B C8";
        let most = pattern::find("the most grass in a frame", TEST).map(|at| pattern::relative(at + 10, 5)).filter(|&most| {
            let game = module::game();
            let data = game.contains(most) && !game.is_code(most) && most % 4 == 0;
            if !data {
                log!("the most grass in a frame: the number isn't in the game's data, it stays as it is");
            }
            data
        });
        Self { most, numbers: Numbers::new() }
    }

    /// On the game's main thread.
    fn update(&mut self) {
        let Some(most) = self.most else { return };
        let most = most as *mut i32;
        let grass = GRASS.get();
        // SAFETY: a whole number in the game's data, which its code reads once for each cluster.
        let now = unsafe { most.read_volatile() };
        self.numbers.from_the_start();
        if let Some(new) = self.numbers.change(now, |own| more_tufts(own, grass)) {
            // SAFETY: as above.
            unsafe { most.write_volatile(new) };
            log!("grass: at most {new} tufts in a frame (it was {now})");
        }
    }
}

/// The shadows of far away things are in two maps that the game draws only now and then. It chooses the version of a thing for
/// them by one distance for all: 160 and 320 m. With longer distances in the tables that would be a detailed one for every
/// tree of the area, in the same frame, so these grow along.
const MAPS: [f32; 3] = [32.0, 160.0, 320.0];

static ORIGINALS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
type VersionFn = unsafe extern "system" fn(usize, *mut f32, f32) -> usize;
type NextVersionFn = unsafe extern "system" fn(usize, u32, f32) -> usize;

fn for_maps(distance: f32) -> f32 {
    if MAPS.contains(&distance) { distance * OBJECTS.get() } else { distance }
}

/// Which version of a thing is drawn, and how far it has faded into the next one.
unsafe extern "system" fn on_version(distances: usize, faded: *mut f32, distance: f32) -> usize {
    // SAFETY: the original with its own arguments.
    unsafe { transmute::<usize, VersionFn>(ORIGINALS[0].load(Relaxed))(distances, faded, for_maps(distance)) }
}

/// The same for things that change without fading. They stay with the version `now` for a bit longer.
unsafe extern "system" fn on_next_version(distances: usize, now: u32, distance: f32) -> usize {
    // SAFETY: as above.
    unsafe { transmute::<usize, NextVersionFn>(ORIGINALS[1].load(Relaxed))(distances, now, for_maps(distance)) }
}

fn far_shadows() {
    let hooks = [
        ("versions of things", "48 83 EC 18 45 33 C0 44 89 02 4C 8B 09", on_version as *const () as usize),
        ("versions without fading", "4C 8B 01 4D 85 C0 0F 84 0E 02 00 00", on_next_version as *const () as usize),
    ];
    for ((what, bytes, detour), original) in hooks.into_iter().zip(&ORIGINALS) {
        let Some(target) = pattern::find_function(what, bytes) else { return };
        // SAFETY: the function the pattern belongs to, with its signature.
        if let Err(e) = unsafe { hook::function_into(target, detour, original) } {
            return log!("{what}: {e}");
        }
    }
}

/// Whether the tables are loaded. An error if one isn't the one it should be, as after an update of the game.
fn ready(repository: &SoloParamRepository) -> Result<bool, &'static str> {
    fn check<P: SoloParam>(repository: &SoloParamRepository) -> Result<bool, &'static str> {
        let holder = repository.solo_param_holders.get(P::INDEX as usize).ok_or(P::NAME)?;
        match holder.get_res_cap(0) {
            Some(table) if table.param_res_cap.struct_name() == P::StructType::NAME => Ok(true),
            Some(_) => Err(P::NAME),
            None => Ok(false),
        }
    }
    Ok(check::<PartsDrawParam>(repository)?
        && check::<GrassLodRangeParam>(repository)?
        && check::<LoadBalancerNewDrawDistScaleParam_win64>(repository)?)
}

struct Tables {
    objects: Numbers<f32>,
    grass: Numbers<f32>,
    under_load: Numbers<f32>,
}

macro_rules! change {
    ($numbers:expr, $row:ident, $rule:expr, $($get:ident $set:ident),+) => {
        $(if let Some(new) = $numbers.change($row.$get(), $rule) {
            $row.$set(new);
        })+
    };
}

impl Tables {
    const fn new() -> Self {
        Self { objects: Numbers::new(), grass: Numbers::new(), under_load: Numbers::new() }
    }

    fn update(&mut self, repository: &mut SoloParamRepository) {
        let (objects, reach, shadows) = (OBJECTS.get(), DRAW_DISTANCE.get(), SHADOW_DISTANCE.get());
        self.objects.from_the_start();
        let mut index = 0;
        while let Some(row) = repository.get_row_by_index_mut::<PartsDrawParam>(index) {
            index += 1;
            // The sky and what belongs to it has no real distance.
            if row.is_no_far_clip_draw() != 0 || row.is_skydome_draw_phase() != 0 {
                continue;
            }
            change!(self.objects, row, |own| longer(own, objects, NEVER),
                lv01_border_dist set_lv01_border_dist,
                lv12_border_dist set_lv12_border_dist,
                lv23_border_dist set_lv23_border_dist,
                lv34_border_dist set_lv34_border_dist,
                lv45_border_dist set_lv45_border_dist,
                tex_lv01_border_dist set_tex_lv01_border_dist);
            // The last two are where the simple version for far away begins. It has to move along, or both are there.
            change!(self.objects, row, |own| longer(own, reach, NEVER),
                draw_dist set_draw_dist,
                distant_view_model_border_dist set_distant_view_model_border_dist,
                limted_activate_border_dist_for_grid set_limted_activate_border_dist_for_grid);
            change!(self.objects, row, |own| longer(own, shadows, NEVER),
                shadow_draw_dist set_shadow_draw_dist,
                shadow_draw_alpha_test_dist set_shadow_draw_alpha_test_dist);
        }

        let grass = GRASS.get();
        self.grass.from_the_start();
        index = 0;
        while let Some(row) = repository.get_row_by_index_mut::<GrassLodRangeParam>(index) {
            index += 1;
            change!(self.grass, row, |own| longer(own, grass, GRASS_NEVER),
                lod0_range set_lod0_range, lod1_range set_lod1_range, lod2_range set_lod2_range);
        }

        let steady = STEADY.on();
        self.under_load.from_the_start();
        index = 0;
        while let Some(row) = repository.get_row_by_index_mut::<LoadBalancerNewDrawDistScaleParam_win64>(index) {
            index += 1;
            change!(self.under_load, row, |own| if steady { 1.0 } else { own },
                draw_dist_scale_end set_draw_dist_scale_end,
                shadw_draw_dist_scale_end set_shadw_draw_dist_scale_end);
        }
    }
}
