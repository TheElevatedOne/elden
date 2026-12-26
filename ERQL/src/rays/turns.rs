//! Whatever bends, characters, plants and flags, has to be brought into its new form for the rays: a shader moves its corners,
//! then the card fits the boxes around its triangles to them. The engine does that in each frame for everything that could be
//! seen a moment ago, however far away it is. With a camp behind the next gate that is 400,000 triangles, a quarter of the time that all
//! rays take. Here each thing has its turn the more seldom the farther away it is. Where it is always stays up to date, only its form waits.
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use elden_common::{
    hook::{self, Registers},
    log, module,
    pattern::{self, Pattern},
};

use super::{test, wanted};

/// The engine decides whether a thing waits: those that nobody has seen for 8 frames have their turn in every 31st. The numbers in it
/// are the places in the thing that are used below.
const DECIDE: &str = "0F B6 B3 78 01 00 00 80 BF 9C 01 00 00 00 4C 8B 80 80 0E 00 00 0F 85 88 00 00 00 8B 93 F0 01 00 00 48 8B 83 08 02 00 00 48 8D \
                      0C 02 4C 3B C1 77 53 80 BF 9D 01 00 00 00 75 4A 80 BF 9F 01 00 00 00 75 60 80 BF 41 01 00 00 00 74 57 48 8B 83 00 02 00 \
                      00 48 8D 0C 02 4C 3B C1 77 09 80 BF 9E 01 00 00 00 74 3E 8B 83 40 01 00 00 33 D2 8B 8B F8 01 00 00 49 03 C0 48 F7 F1 48 \
                      85 D2 74 25 41 0F B6 F4 EB 1F 8B 83 40 01 00 00 33 D2 8B 8B F4 01 00 00 49 03 C0 48 F7 F1 40 0F B6 F6 48 85 D2 41 0F 45 \
                      F4 80 BB 47 01 00 00 00 74";
/// In it: where all ways come together. There `rbx` is the thing, `r8` the number of the frame, and `rsi` whether it waits.
const DECIDED: usize = 0xA3;
/// Further on in the same function: takes where the thing is, and what its bones are.
const PLACE: (usize, &str) = (0x110, "0F 28 83 10 01 00 00");
const BONES: (usize, &str) = (0x1D0, "48 8B 83 D0 01 00 00");
/// A number of its own for each thing, so that not all have their turn in the same frame.
const NUMBER: usize = 0x140;

/// In the engine's context: where the camera is, the last row of its place in the world.
const CAMERA: usize = 0x170 + 0x30;

/// Where the camera of the scene is.
static PLACES: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
static KNOWN: AtomicBool = AtomicBool::new(false);

/// The scene is being drawn with this context.
///
/// # Safety
/// It is one of the engine, used by this thread.
pub unsafe fn see_camera(context: usize) {
    // SAFETY: as the caller says.
    let place = unsafe { *((context + CAMERA) as *const [f32; 3]) };
    if place.iter().all(|v| v.is_finite()) {
        for (kept, v) in PLACES.iter().zip(place) {
            kept.store(v.to_bits(), Relaxed);
        }
        KNOWN.store(true, Relaxed);
    }
}

/// In every how many frames a thing has its turn. Plants only sway, and nobody sees how exactly in a shadow or a mirror.
fn turns(distance: f32, has_bones: bool) -> u64 {
    let far = match distance {
        ..15.0 => 1,
        ..30.0 => 2,
        ..60.0 => 4,
        _ => 8,
    };
    if has_bones { far } else { far * 4 }
}

unsafe extern "system" fn decided(r: &mut Registers) {
    if !KNOWN.load(Relaxed) || !wanted() {
        return;
    }
    let thing = r.rbx as usize;
    // SAFETY: the engine's own thing, whose places are those of the code that was compared.
    let (place, bones, number) = unsafe {
        (*((thing + PLACE.0) as *const [f32; 3]), *((thing + BONES.0) as *const usize), *((thing + NUMBER) as *const u32))
    };
    let distance = place.iter().zip(&PLACES).map(|(a, b)| (a - f32::from_bits(b.load(Relaxed))).powi(2)).sum::<f32>().sqrt();
    let turns = (turns(distance, bones != 0) as f32 * test(2, 1.0)) as u64;
    let waits = turns > 1 && (r.r8 + u64::from(number)) % turns != 0;
    #[cfg(feature = "rig")]
    count::see(distance, bones != 0, r.rsi as u8 != 0, waits);
    if waits {
        r.rsi = 1;
    }
}

pub fn follow() {
    let install = || -> Result<(), String> {
        let decide = pattern::find("turns", DECIDE).ok_or("the place isn't found")?;
        let function = module::function_start(decide).ok_or("its function isn't found")?;
        for (_, code) in [PLACE, BONES] {
            if !Pattern::new(code).find_all(module::game()).into_iter().any(|at| (decide..function + 0x500).contains(&at)) {
                return Err("things are described in another way".into());
            }
        }
        // SAFETY: a whole instruction of seven bytes, and jumps only lead to its beginning.
        unsafe { hook::place(decide + DECIDED, decided) }
    };
    if let Err(e) = install() {
        log!("rays: everything is brought up to date in each frame: {e}");
    }
}

/// How many things have their turn.
#[cfg(feature = "rig")]
mod count {
    use super::*;

    static COUNTS: [[AtomicU32; 3]; 8] = [const { [const { AtomicU32::new(0) }; 3] }; 8];

    pub fn see(distance: f32, bones: bool, waited: bool, waits: bool) {
        let band = usize::from(distance >= 15.0) + usize::from(distance >= 30.0) + usize::from(distance >= 60.0);
        let c = &COUNTS[band + 4 * usize::from(bones)];
        c[usize::from(waited) + usize::from(!waited && waits) * 2].fetch_add(1, Relaxed);
    }

    /// Every 600 frames.
    pub fn tell() {
        let text = COUNTS.iter().enumerate().map(|(i, c)| {
            let [now, before, new] = [0, 1, 2].map(|k| c[k].swap(0, Relaxed) as f32 / 600.0);
            format!("{}{} {now:.1}+{before:.1}+{new:.1}", if i < 4 { "plants" } else { "bones" }, [" near", " <30", " <60", " far"][i % 4])
        });
        log!("rays: things with their turn + waiting anyway + waiting now, per frame: {}", text.collect::<Vec<_>>().join(", "));
    }
}

#[cfg(feature = "rig")]
pub use count::tell;

#[cfg(test)]
mod tests {
    use super::turns;

    #[test]
    fn far_things_wait_longer() {
        assert_eq!([5.0, 20.0, 40.0, 200.0].map(|d| turns(d, true)), [1, 2, 4, 8]);
        assert_eq!([5.0, 20.0, 40.0, 200.0].map(|d| turns(d, false)), [4, 8, 16, 32]);
        // Whatever isn't a number is far away.
        assert_eq!(turns(f32::NAN, true), 8);
    }
}
