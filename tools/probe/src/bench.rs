//! Records frames: when each began, how long the main thread was in Present, how long the graphics card worked.
use std::{
    fmt::Write as _,
    fs,
    sync::{
        Mutex,
        atomic::{AtomicI64, Ordering::Relaxed},
    },
    time::Duration,
};

use elden_common::time::{ticks, to_ms};

#[derive(Clone, Copy)]
pub struct Frame {
    pub ms: f64,
    pub present: f64,
    pub gpu: f64,
    /// Metres of the ride, to find the same place in another run.
    pub at: f32,
}

static FRAMES: Mutex<Option<Vec<Frame>>> = Mutex::new(None);
static LAST: AtomicI64 = AtomicI64::new(0);
static PRESENT_BEGAN: AtomicI64 = AtomicI64::new(0);
static PRESENT_TOOK: AtomicI64 = AtomicI64::new(0);
pub static COUNT: AtomicI64 = AtomicI64::new(0);

pub fn frame_begin(_: f32) {
    let now = ticks();
    let last = LAST.swap(now, Relaxed);
    COUNT.fetch_add(1, Relaxed);
    if let Some(frames) = FRAMES.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        frames.push(Frame {
            ms: to_ms(now - last),
            present: to_ms(PRESENT_TOOK.swap(0, Relaxed)),
            gpu: crate::gpu::FRAME_US.load(Relaxed) as f64 / 1000.0,
            at: crate::ride::distance().unwrap_or(0.0) as f32,
        });
    }
}

pub fn present_begin() {
    PRESENT_BEGAN.store(ticks(), Relaxed);
}

pub fn present_end() {
    PRESENT_TOOK.store(ticks() - PRESENT_BEGAN.load(Relaxed), Relaxed);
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
    let over = |limit: f64| ms.iter().filter(|m| **m > limit).count();
    format!(
        "{} frames, {:.1} fps; ms median {:.2} p95 {:.2} p99 {:.2} max {:.1}; over 25: {} over 50: {}; gpu median {:.2} p99 {:.2}; present median {:.2}",
        ms.len(), ms.len() as f64 * 1000.0 / total, at(&ms, 0.5), at(&ms, 0.95), at(&ms, 0.99), at(&ms, 1.0),
        over(25.0), over(50.0), at(&gpu, 0.5), at(&gpu, 0.99), at(&present, 0.5)
    )
}

pub fn save(name: &str, frames: &[Frame]) {
    let mut text = String::from("ms,present,gpu,at\n");
    for f in frames {
        let _ = writeln!(text, "{:.3},{:.3},{:.3},{:.1}", f.ms, f.present, f.gpu, f.at);
    }
    let _ = fs::write(crate::io::folder().join(format!("frames-{name}.csv")), text);
}
