//! For the test rig: writes down which thread comes to which step when, for a few frames (Test.Q, any new number).
use std::{
    sync::{Mutex, atomic::{AtomicU32, Ordering::Relaxed}},
    time::Instant,
};

use elden_common::log;

use crate::{jitter, resolution, settings::test};

static STATE: Mutex<Option<(Instant, Vec<String>)>> = Mutex::new(None);
static SEEN: AtomicU32 = AtomicU32::new(0);

pub fn note(what: &str) {
    let wanted = test(16, 0.0).to_bits();
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if SEEN.swap(wanted, Relaxed) != wanted {
        *state = Some((Instant::now(), Vec::new()));
    }
    let Some((start, lines)) = state.as_mut() else { return };
    // SAFETY: a plain call.
    let thread = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
    lines.push(format!("{:8.3} ms  thread {thread:5}  frame {:5} share {:.2} present {:5}  {what}", start.elapsed().as_secs_f64() * 1000.0, jitter::frame(), resolution::share(), crate::gpu::FRAME.load(Relaxed)));
    if lines.len() >= 90 {
        for line in lines.iter() {
            log!("ORDER {line}");
        }
        *state = None;
    }
}
