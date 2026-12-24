//! The controller of the test game. The game sees no other: both functions it imports from XInput are ours.
use std::{
    sync::{Mutex, atomic::{AtomicU32, Ordering::Relaxed}},
    time::{Duration, Instant},
};

use elden_common::iat::{self, Import};

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Pad {
    pub buttons: u16,
    pub lt: u8,
    pub rt: u8,
    pub sticks: [i16; 4],
}

#[repr(C)]
struct State {
    packet: u32,
    pad: Pad,
}

struct Held {
    pad: Pad,
    until: Option<Instant>,
}

static HELD: Mutex<Held> = Mutex::new(Held { pad: Pad { buttons: 0, lt: 0, rt: 0, sticks: [0; 4] }, until: None });
static PACKET: AtomicU32 = AtomicU32::new(1);

const BUTTONS: [(&str, u16); 14] = [
    ("UP", 1), ("DOWN", 2), ("LEFT", 4), ("RIGHT", 8), ("START", 0x10), ("BACK", 0x20), ("LS", 0x40), ("RS", 0x80),
    ("LB", 0x100), ("RB", 0x200), ("A", 0x1000), ("B", 0x2000), ("X", 0x4000), ("Y", 0x8000),
];

/// "A+LB lx ly rx ry lt rt", everything after the buttons can be left out; "-" for no button.
pub fn parse(words: &[&str]) -> Option<Pad> {
    let mut pad = Pad::default();
    for name in words.first()?.split('+').filter(|n| *n != "-") {
        pad.buttons |= BUTTONS.iter().find(|(b, _)| b.eq_ignore_ascii_case(name))?.1;
    }
    let mut numbers = [0f32; 6];
    for (slot, word) in numbers.iter_mut().zip(&words[1..]) {
        *slot = word.parse().ok()?;
    }
    pad.sticks = [0, 1, 2, 3].map(|i| (numbers[i].clamp(-1.0, 1.0) * 32767.0) as i16);
    pad.lt = (numbers[4].clamp(0.0, 1.0) * 255.0) as u8;
    pad.rt = (numbers[5].clamp(0.0, 1.0) * 255.0) as u8;
    Some(pad)
}

pub fn hold(pad: Pad, time: Option<Duration>) {
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    *held = Held { pad, until: time.map(|t| Instant::now() + t) };
    PACKET.fetch_add(1, Relaxed);
}

unsafe extern "system" fn get_state(user: u32, out: *mut State) -> u32 {
    if user != 0 || out.is_null() {
        return 1167; // ERROR_DEVICE_NOT_CONNECTED
    }
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    if held.until.is_some_and(|t| Instant::now() >= t) {
        *held = Held { pad: Pad::default(), until: None };
        PACKET.fetch_add(1, Relaxed);
    }
    // SAFETY: the game's own buffer.
    unsafe { *out = State { packet: PACKET.load(Relaxed), pad: held.pad } };
    0
}

unsafe extern "system" fn set_state(user: u32, _vibration: usize) -> u32 {
    if user == 0 { 0 } else { 1167 }
}

pub fn install() -> bool {
    let a = iat::hook(Import::Ordinal("XINPUT1_4.dll", 2), get_state as *const () as usize);
    let b = iat::hook(Import::Ordinal("XINPUT1_4.dll", 3), set_state as *const () as usize);
    a.is_some() && b.is_some()
}
