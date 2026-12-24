//! How often characters move. In every frame the game does that only for the ten most important ones in view, for a few more
//! in every second or fifth, and for the others twice in a second.
use elden_common::{log, numbers::Numbers};
use eldenring::cs::WorldChrManDbg;
use fromsoftware_shared::FromStatic;

use crate::settings::ANIMATIONS;

/// Characters that move in every frame and in every second one: normally, under load, and under heavy load.
const NEAR: [i32; 3] = [40, 25, 12];
const FAR: [i32; 3] = [40, 30, 20];
/// Up to this distance also those out of view move often. They come back into view, and their shadows are in it.
const OUT_OF_VIEW: f32 = 40.0;
/// Up to this distance those in view can be among the ones that move in every frame.
const IN_VIEW: f32 = 250.0;

pub struct Limits {
    counts: Numbers<i32>,
    distances: Numbers<f32>,
    odd: bool,
}

impl Limits {
    pub const fn new() -> Self {
        Self { counts: Numbers::new(), distances: Numbers::new(), odd: false }
    }

    /// On the game's main thread.
    pub fn update(&mut self) {
        // SAFETY: as above.
        let Ok(limits) = (unsafe { WorldChrManDbg::instance_mut() }) else { return };
        let (near, far) = (&mut limits.omission_update_num_near, &mut limits.omission_update_num_far);
        let counts = [
            (&mut near.normal, NEAR[0]),
            (&mut near.overload, NEAR[1]),
            (&mut near.emergency, NEAR[2]),
            (&mut far.normal, FAR[0]),
            (&mut far.overload, FAR[1]),
            (&mut far.emergency, FAR[2]),
        ];
        let distances = [
            (&mut limits.close_omission_threshold, OUT_OF_VIEW),
            (&mut limits.offscreen_omission_distance, OUT_OF_VIEW),
            (&mut limits.omission_level_transition_distance, IN_VIEW),
        ];
        // An update of the game may have moved them.
        if self.odd
            || counts.iter().any(|(n, _)| !(1..=1000).contains(&**n))
            || distances.iter().any(|(d, _)| !(1.0..=10000.0).contains(&**d))
        {
            if !std::mem::replace(&mut self.odd, true) {
                log!("animation: the limits aren't where they are expected, they stay as they are");
            }
            return;
        }
        let on = ANIMATIONS.on();
        self.counts.from_the_start();
        for (place, more) in counts {
            if let Some(new) = self.counts.change(*place, |own| if on { own.max(more) } else { own }) {
                *place = new;
            }
        }
        self.distances.from_the_start();
        for (place, more) in distances {
            if let Some(new) = self.distances.change(*place, |own| if on { own.max(more) } else { own }) {
                *place = new;
            }
        }
    }
}
