//! How far around the player the land is there in full detail. It comes in squares of 256 m; those further away than this
//! distance are replaced by simple models of large areas.
use std::sync::{
    Mutex,
    atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed},
};

use elden_common::{
    hook::{self, Registers},
    log,
    numbers::Numbers,
    pattern,
};

use crate::settings::LAND;

/// Where the object that decides about the squares has the one with the distance, and where that one has it.
static LIMITS: AtomicUsize = AtomicUsize::new(0);
static DISTANCE: AtomicUsize = AtomicUsize::new(0);

pub fn follow() {
    // It gets the distance twice: squares are loaded a bit closer than they are dropped.
    let twice = "49 8B 8E ?? ?? ?? ?? E8 ?? ?? ?? ?? 44 0F 28 D8 49 8B 8E ?? ?? ?? ?? E8 ?? ?? ?? ?? 44 0F 28 F0";
    let Some(at) = pattern::find("land", twice) else { return };
    let getter = pattern::relative(at + 8, 4);
    // SAFETY: a function of the game that the pattern showed. It should begin with "movss xmm0, [rcx + distance]".
    let code = unsafe { (getter as *const [u8; 5]).read() };
    if code[..4] != [0xF3, 0x0F, 0x10, 0x41] {
        return log!("land: the distance isn't where it is expected, it stays as it is");
    }
    DISTANCE.store(code[4] as usize, Relaxed);
    // SAFETY: an offset inside of an instruction that the pattern matched.
    LIMITS.store(unsafe { ((at + 3) as *const u32).read_unaligned() } as usize, Relaxed);
    // SAFETY: nothing jumps into the middle of that instruction.
    if let Err(e) = unsafe { hook::place(at, on_reading) } {
        log!("land: {e}");
    }
}

unsafe extern "system" fn on_reading(registers: &mut Registers) {
    static OWN: Mutex<Numbers<f32>> = Mutex::new(Numbers::new());
    static LAST: AtomicU32 = AtomicU32::new(0);
    // SAFETY: the game reads the same places right after this.
    unsafe {
        let limits = ((registers.r14 as usize + LIMITS.load(Relaxed)) as *const usize).read();
        if limits == 0 {
            return;
        }
        let distance = (limits + DISTANCE.load(Relaxed)) as *mut f32;
        let now = distance.read();
        let scale = LAND.get();
        // A new object, made for a world that was just loaded, has the game's own value again.
        if now.to_bits() == LAST.load(Relaxed) && scale == 1.0 {
            return;
        }
        let mut own = OWN.lock().unwrap_or_else(|e| e.into_inner());
        own.from_the_start();
        if let Some(new) = own.change(now, |own| own * scale) {
            distance.write(new);
        }
        LAST.store(distance.read().to_bits(), Relaxed);
    }
}
