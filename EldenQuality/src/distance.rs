//! How far away things are drawn, and from where on with less detail: numbers in the game's own tables, with a row for
//! each kind of object and of grass.
use elden_common::{
    config, game, log,
    numbers::{Numbers, longer},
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
    let Some(tasks) = game::wait_for_tasks() else { return };
    let (mut tables, mut limits) = (Tables::new(), Limits::new());
    let (mut frame, mut seen, mut stopped) = (0u32, 0, false);
    game::on_frame(tasks, CSTaskGroupIndex::FrameBegin, move |_| {
        frame = frame.wrapping_add(1);
        let changed = seen != config::generation();
        if !(changed || frame % EVERY == 0) {
            return;
        }
        seen = config::generation();
        limits.update();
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
