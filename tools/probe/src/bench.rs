//! Records frames: when each began, how long the main thread was in Present, how long the graphics card worked.
use std::{
    fmt::Write as _,
    fs,
    sync::{
        Mutex,
        atomic::{AtomicI64, AtomicU32, AtomicUsize, Ordering::Relaxed},
    },
    time::Duration,
};

use elden_common::time::{ticks, to_ms};
use windows::Win32::System::Threading::GetCurrentThreadId;

#[derive(Clone, Copy)]
pub struct Frame {
    pub ms: f64,
    pub present: f64,
    pub gpu: f64,
    /// Metres of the ride, to find the same place in another run.
    pub at: f32,
    /// How much time the game thinks has gone by, in ms.
    pub time: f64,
}

static FRAMES: Mutex<Option<Vec<Frame>>> = Mutex::new(None);
/// When pictures went to the window. With frame generation these are more than the game's frames.
static SHOWN: Mutex<Vec<i64>> = Mutex::new(Vec::new());
static LAST: AtomicI64 = AtomicI64::new(0);
static PRESENT_BEGAN: AtomicI64 = AtomicI64::new(0);
static PRESENT_TOOK: AtomicI64 = AtomicI64::new(0);
pub static COUNT: AtomicI64 = AtomicI64::new(0);

static GAME_THREAD: AtomicU32 = AtomicU32::new(0);

pub fn is_game_thread() -> bool {
    // SAFETY: a plain call.
    GAME_THREAD.load(Relaxed) == unsafe { GetCurrentThreadId() }
}

static STACK: AtomicUsize = AtomicUsize::new(0);

/// When the frame began, how long ago that is in ms, the main thread and the upper end of its stack.
pub fn now() -> (i64, f64, u32, usize) {
    let began = LAST.load(Relaxed);
    (began, to_ms(ticks() - began), GAME_THREAD.load(Relaxed), STACK.load(Relaxed))
}

pub fn frame_begin(time: f32) {
    let base: usize;
    // SAFETY: the thread's own description, where Windows keeps the upper end of its stack.
    unsafe { std::arch::asm!("mov {}, gs:[8]", out(reg) base) };
    STACK.store(base, Relaxed);
    // SAFETY: a plain call.
    GAME_THREAD.store(unsafe { GetCurrentThreadId() }, Relaxed);
    crate::gpu::end_frame();
    crate::pool::frame();
    crate::watch::FRAME.fetch_add(1, Relaxed);
    let now = ticks();
    let last = LAST.swap(now, Relaxed);
    COUNT.fetch_add(1, Relaxed);
    if let Some(frames) = FRAMES.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        frames.push(Frame {
            ms: to_ms(now - last),
            present: to_ms(PRESENT_TOOK.swap(0, Relaxed)),
            gpu: crate::gpu::FRAME_US.load(Relaxed) as f64 / 1000.0,
            at: crate::ride::distance().unwrap_or(0.0) as f32,
            time: f64::from(time) * 1000.0,
        });
    }
}

pub fn present_begin() {
    PRESENT_BEGAN.store(ticks(), Relaxed);
}

pub fn present_end() {
    let now = ticks();
    PRESENT_TOOK.store(now - PRESENT_BEGAN.load(Relaxed), Relaxed);
    if FRAMES.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
        SHOWN.lock().unwrap_or_else(|e| e.into_inner()).push(now);
    }
}

/// How evenly the pictures were shown since the last time.
fn shown() -> String {
    let times = std::mem::take(&mut *SHOWN.lock().unwrap_or_else(|e| e.into_inner()));
    let gaps: Vec<f64> = times.windows(2).map(|w| to_ms(w[1] - w[0])).collect();
    if gaps.len() < 4 {
        return "nothing shown".into();
    }
    let mean = gaps.iter().sum::<f64>() / gaps.len() as f64;
    let spread = (gaps.iter().map(|g| (g - mean).powi(2)).sum::<f64>() / gaps.len() as f64).sqrt();
    // Computed and drawn pictures take turns, so the even gaps are of one kind and the odd ones of the other.
    let turn = |odd: usize| gaps.iter().skip(odd).step_by(2).sum::<f64>() / (gaps.len() / 2).max(1) as f64;
    let mut sorted = gaps.clone();
    sorted.sort_by(f64::total_cmp);
    format!(
        "shown {:.1}/s, gaps {:.2} spread {:.2} p1 {:.2} p99 {:.2} max {:.1} turns {:.2}/{:.2}",
        1000.0 / mean, mean, spread, at(&sorted, 0.01), at(&sorted, 0.99), at(&sorted, 1.0), turn(0), turn(1)
    )
}

/// Every frame of the next `time`.
pub fn record(time: Duration) -> Vec<Frame> {
    *FRAMES.lock().unwrap_or_else(|e| e.into_inner()) = Some(Vec::with_capacity(20_000));
    std::thread::sleep(time);
    FRAMES.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default()
}

pub fn start() {
    *FRAMES.lock().unwrap_or_else(|e| e.into_inner()) = Some(Vec::with_capacity(50_000));
}

pub fn finish() -> Vec<Frame> {
    FRAMES.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default()
}

fn at(sorted: &[f64], share: f64) -> f64 {
    sorted.get(((sorted.len() as f64 - 1.0) * share).round() as usize).copied().unwrap_or(0.0)
}

pub fn summary(frames: &[Frame]) -> String {
    if frames.is_empty() {
        return "no frames".into();
    }
    let sorted = |f: fn(&Frame) -> f64| {
        let mut v: Vec<f64> = frames.iter().map(f).collect();
        v.sort_by(f64::total_cmp);
        v
    };
    let (ms, gpu, present) = (sorted(|f| f.ms), sorted(|f| f.gpu), sorted(|f| f.present));
    let total: f64 = ms.iter().sum();
    let game: f64 = frames.iter().map(|f| f.time).sum();
    let over = |limit: f64| ms.iter().filter(|m| **m > limit).count();
    format!(
        "{} frames, {:.1} fps; ms median {:.2} p95 {:.2} p99 {:.2} max {:.1}; over 25: {} over 50: {}; gpu median {:.2} p99 {:.2}; present median {:.2}; game speed {:.3}; {}",
        ms.len(), ms.len() as f64 * 1000.0 / total, at(&ms, 0.5), at(&ms, 0.95), at(&ms, 0.99), at(&ms, 1.0),
        over(25.0), over(50.0), at(&gpu, 0.5), at(&gpu, 0.99), at(&present, 0.5), game / total, shown()
    )
}

pub fn save(name: &str, frames: &[Frame]) {
    let mut text = String::from("ms,present,gpu,at\n");
    for f in frames {
        let _ = writeln!(text, "{:.3},{:.3},{:.3},{:.1}", f.ms, f.present, f.gpu, f.at);
    }
    let _ = fs::write(crate::io::folder().join(format!("frames-{name}.csv")), text);
}
