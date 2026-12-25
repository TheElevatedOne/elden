//! What the engine throws away, a buffer or a picture, it keeps for three more frames, because the graphics card may still be
//! using it. That isn't always enough: with much work the card is three frames behind, and one more is just being made. Windows
//! keeps such memory until the card is done with it. Linux doesn't, and a card that reads what is gone stops, and with it
//! everything on the screen. Here it takes three frames longer. Nothing else waits for that.
use crate::{log, memory, module, pattern::Pattern};

/// Where a thing that was thrown away gets its number of frames, one more than its owner asked for.
const COUNT: &str = "0F 10 53 10 0F 11 54 24 38 0F 10 4B 20 0F 11 4C 24 48 66 0F 73 DA 08 66 0F 7E D0 FF C0 89 44 24 40 48 8B 7E 10";
const AT: usize = 18;
/// Loads the number, adds four, and stores it, in as many bytes.
const LONGER: [u8; 15] = [0x8B, 0x43, 0x18, 0x83, 0xC0, 0x04, 0x89, 0x44, 0x24, 0x40, 0x0F, 0x1F, 0x44, 0x00, 0x00];
/// The same place when another of our mods has been there.
const DONE: &str = "0F 10 53 10 0F 11 54 24 38 0F 10 4B 20 0F 11 4C 24 48 8B 43 18 83 C0 04 89 44 24 40 0F 1F 44 00 00 48 8B 7E 10";

/// Each of our mods calls this at its start, so that it is done whichever of them are there.
pub fn have() {
    let find = |text| Pattern::new(text).find_all(module::game());
    match find(COUNT)[..] {
        // SAFETY: whole instructions of the engine that nothing jumps into. They do the same as before with another number, and
        // the second register that they filled isn't used behind them.
        [at] => unsafe {
            memory::patch(at + AT, &LONGER);
        },
        _ if find(DONE).len() == 1 => {}
        _ => log!("what the game throws away: its place isn't found, it is let go as early as before"),
    }
}
