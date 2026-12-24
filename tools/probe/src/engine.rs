//! Writes down which of the engine's own settings the game reads, with their defaults: start it with ELDEN_SETTINGS=1.
use std::{
    collections::HashSet,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
};

use elden_common::{hook, log, module};
use windows::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;

static ORIGINALS: [AtomicUsize; 6] = [const { AtomicUsize::new(0) }; 6];
static SEEN: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

/// The game's text: allocator, eight characters or a pointer to more, length, room.
unsafe fn text(at: *const usize) -> String {
    // SAFETY: as the game passes it.
    unsafe {
        let (length, room) = (at.add(3).read(), at.add(4).read());
        let start = if room < 8 { at.add(1).cast::<u16>() } else { at.add(1).read() as *const u16 };
        String::from_utf16_lossy(std::slice::from_raw_parts(start, length.min(200)))
    }
}

unsafe fn note(name: *const usize, kind: &str, default: String, result: String) {
    // SAFETY: as above.
    let name = unsafe { text(name) };
    if SEEN.lock().unwrap_or_else(|e| e.into_inner()).insert(name.clone()) {
        log!("setting: {name} {kind} {default} -> {result}");
        if std::env::var("ELDEN_SETTINGS").is_ok_and(|list| list.split(',').any(|n| n == name)) {
            let mut frames = [std::ptr::null_mut(); 12];
            // SAFETY: room for as many frames as it is told.
            let count = unsafe { RtlCaptureStackBackTrace(0, &mut frames, None) } as usize;
            let places: Vec<_> = frames[..count].iter().map(|f| crate::crash::place(*f as usize)).collect();
            log!("  read from {}", places.join(" "));
        }
    }
}

macro_rules! getter {
    ($name:ident, $slot:expr, $type:ty, $kind:expr) => {
        unsafe extern "system" fn $name(map: usize, name: *const usize, default: $type, more: usize) -> $type {
            // SAFETY: the original with its own arguments.
            unsafe {
                let f: unsafe extern "system" fn(usize, *const usize, $type, usize) -> $type =
                    std::mem::transmute(ORIGINALS[$slot].load(Relaxed));
                let result = f(map, name, default, more);
                note(name, $kind, format!("{default:?}"), format!("{result:?}"));
                result
            }
        }
    };
}
getter!(kind0, 0, u32, "a");
getter!(kind1, 1, u8, "switch");
getter!(kind2, 2, u32, "b");
getter!(kind3, 3, f32, "number");
getter!(kind4, 4, i32, "c");
getter!(kind5, 5, i32, "whole");

pub fn watch() {
    if std::env::var_os("ELDEN_SETTINGS").is_none() {
        return;
    }
    let base = module::game().base;
    let functions: [(usize, usize); 6] = [
        (0x1ee73b0, kind0 as *const () as usize),
        (0x1ee7540, kind1 as *const () as usize),
        (0x1ee7820, kind2 as *const () as usize),
        (0x1ee7ae0, kind3 as *const () as usize),
        (0x1ee7de0, kind4 as *const () as usize),
        (0x1ee7230, kind5 as *const () as usize),
    ];
    for (slot, (at, detour)) in functions.into_iter().enumerate() {
        // SAFETY: functions of this version of the game with these arguments.
        if let Err(e) = unsafe { hook::function_into(base + at, detour, &ORIGINALS[slot]) } {
            log!("settings {slot}: {e}");
        }
    }
}
