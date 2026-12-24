//! How often characters are animated: the game's limits for it, and what each character gets at the moment.
use std::{collections::BTreeMap, fmt::Write as _};

use eldenring::cs::{CSCamera, WorldChrMan, WorldChrManDbg};
use fromsoftware_shared::FromStatic;

/// `animation [NAME VALUE ...]`
pub fn command(words: &[String]) -> Result<String, String> {
    // SAFETY: on the game's main thread.
    let (man, all) = unsafe { (WorldChrManDbg::instance_mut(), WorldChrMan::instance()) };
    let (man, all) = (man.map_err(|_| "not yet")?, all.map_err(|_| "no world")?);
    let mut words = words;
    while let [name, value, others @ ..] = words {
        let v: f32 = value.parse().map_err(|_| "no number")?;
        match name.as_str() {
            "near" => man.omission_update_num_near.normal = v as i32,
            "near2" => man.omission_update_num_near.overload = v as i32,
            "near3" => man.omission_update_num_near.emergency = v as i32,
            "far" => man.omission_update_num_far.normal = v as i32,
            "far2" => man.omission_update_num_far.overload = v as i32,
            "far3" => man.omission_update_num_far.emergency = v as i32,
            "close" => man.close_omission_threshold = v,
            "offscreen" => man.offscreen_omission_distance = v,
            "transition" => man.omission_level_transition_distance = v,
            _ => return Err(format!("no value {name}")),
        }
        words = others;
    }
    let (near, far) = (&man.omission_update_num_near, &man.omission_update_num_far);
    // SAFETY: a plain number in the game's object.
    let kind = unsafe { (&raw const man.omission_update_num_type).cast::<i32>().read() };
    let mut out = format!(
        "load {kind} near {} {} {} far {} {} {} close {} offscreen {} transition {} priorities {} {} {} {}\n",
        near.normal, near.overload, near.emergency, far.normal, far.overload, far.emergency, man.close_omission_threshold,
        man.offscreen_omission_distance, man.omission_level_transition_distance, man.update_priority_modifier_onscreen_recent,
        man.update_priority_modifier_onscreen, man.update_priority_modifier_npc, man.update_priority_modifier_lower_body_turn_requested,
    );
    // SAFETY: as above.
    let camera = unsafe { CSCamera::instance() }.map_err(|_| "no camera")?.pers_cam_1.matrix;
    let mut modes: BTreeMap<i32, Vec<(i32, i32)>> = BTreeMap::new();
    for entry in all.chr_inses_by_distance.iter() {
        // SAFETY: the game keeps the list up to date.
        let chr = unsafe { entry.chr_ins.as_ref() };
        // SAFETY: a plain number in the game's object.
        let mode = unsafe { (&raw const chr.omission_mode).cast::<i32>().read() };
        let p = chr.modules.physics.position;
        let to = [p.0 - camera.3.0, p.1 - camera.3.1, p.2 - camera.3.2];
        let along = |axis: [f32; 3]| axis.iter().zip(to).map(|(a, b)| a * b).sum::<f32>();
        let right = along([camera.0.0, camera.0.1, camera.0.2]);
        let ahead = along([camera.2.0, camera.2.1, camera.2.2]);
        modes.entry(mode).or_default().push((right.atan2(ahead).to_degrees() as i32, right.hypot(ahead) as i32));
    }
    for (mode, mut places) in modes {
        places.sort();
        let _ = write!(out, "{mode}: {} characters (angle/distance)", places.len());
        for (angle, distance) in places {
            let _ = write!(out, " {angle}/{distance}");
        }
        out.push('\n');
    }
    Ok(out)
}
