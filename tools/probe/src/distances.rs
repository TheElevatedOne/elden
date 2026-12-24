//! The game's tables of distances, as they are at the moment.
use std::fmt::Write as _;

use eldenring::cs::{GrassLodRangeParam, LoadBalancerNewDrawDistScaleParam_win64, PartsDrawParam, SoloParamRepository};
use fromsoftware_shared::FromStatic;

pub fn command() -> Result<String, String> {
    // SAFETY: on the game's main thread.
    let repository = unsafe { SoloParamRepository::instance() }.map_err(|_| "not yet")?;
    let mut out = String::from("tables\n");
    for (id, r) in repository.rows::<PartsDrawParam>() {
        let _ = writeln!(
            out,
            "parts {id}: lod {} {} {} {} {} tex {} draw {} fade {} shadow {} alpha {} far {} {} type {} offset {} scale {} sky {}{}",
            r.lv01_border_dist(), r.lv12_border_dist(), r.lv23_border_dist(), r.lv34_border_dist(), r.lv45_border_dist(),
            r.tex_lv01_border_dist(), r.draw_dist(), r.draw_fade_range(), r.shadow_draw_dist(), r.shadow_draw_alpha_test_dist(),
            r.distant_view_model_border_dist(), r.limted_activate_border_dist_for_grid(), r.lod_type(), r.shadow_draw_lod_offset(),
            r.lb_draw_dist_scale_param_id(), r.is_no_far_clip_draw(), r.is_skydome_draw_phase(),
        );
    }
    for (id, r) in repository.rows::<GrassLodRangeParam>() {
        let _ = writeln!(out, "grass {id}: {} {} {}", r.lod0_range(), r.lod1_range(), r.lod2_range());
    }
    for (id, r) in repository.rows::<LoadBalancerNewDrawDistScaleParam_win64>() {
        let _ = writeln!(
            out,
            "load {id}: draw levels {}-{} scale {}-{} shadow levels {}-{} scale {}-{}",
            r.draw_dist_lv_begin(), r.draw_dist_lv_end(), r.draw_dist_scale_begin(), r.draw_dist_scale_end(),
            r.shadw_draw_dist_lv_begin(), r.shadw_draw_dist_lv_end(), r.shadw_draw_dist_scale_begin(), r.shadw_draw_dist_scale_end(),
        );
    }
    Ok(out)
}
