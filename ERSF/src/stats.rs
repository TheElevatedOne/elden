//! Only in builds for the test rig: how often things happen, written to the log every ten seconds.
use std::{
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::Duration,
};

use elden_common::log;

pub struct Count(pub &'static str, pub AtomicU64);

impl Count {
    pub const fn new(name: &'static str) -> Self {
        Self(name, AtomicU64::new(0))
    }

    pub fn add(&self, n: u64) {
        self.1.fetch_add(n, Relaxed);
    }
}

macro_rules! counts {
    ($($name:ident = $text:expr;)*) => {
        $(pub static $name: Count = Count::new($text);)*
        static ALL: &[&Count] = &[$(&$name),*];
    };
}

counts! {
    SIGNAL_NEW = "signals made";
    SIGNAL_SET = "turned on or off";
    SIGNAL_WAIT = "waited for";
    SIGNAL_SLEPT = "slept";
    READ = "read locks";
    WRITE = "write locks";
    MUTEX = "mutex locks";
    GATE = "gates";
    SEMAPHORE = "semaphores";
    THEIRS = "the game's own";
    SEARCHES = "searches for controllers";
    BLOCKS = "blocks freed";
    BLOCK_STEPS = "steps for that";
    BLOCKS_WAIT = "blocks that wait";
    HEAPS_LEFT = "lists of heaps left alone";
    PARAMS = "light settings";
    PARAMS_MIXED = "of them mixed";
    PARAMS_FRAMES = "frames";
    PARAMS_GONE = "because regions went";
    PARAMS_FIXED = "places changed";
    PARAMS_JUMP = "weight jumped";
    PARAMS_TIME = "time jumped";
    PARAMS_NEW = "regions came";
    PARAMS_FADE = "fading";
    PARAMS_LATE = "late by over 1 %";
    GRASS_MOVED = "tufts moved";
    WALLS = "shadow walls without shader";
    COPIES = "shadow maps copied in parts";
    COPIED_PERCENT = "their size in percent, summed";
    COPIES_WHOLE = "copied whole";
    SHELTER_DRAWN = "shelter maps drawn";
    SHELTER_KEPT = "kept";
    CLUSTERS = "clusters of grass";
    TUFTS = "their tufts";
    TUFTS_SEEN = "of them seen";
}

pub fn follow() {
    let mut before = vec![0; ALL.len()];
    loop {
        std::thread::sleep(Duration::from_secs(10));
        let line: Vec<String> = ALL
            .iter()
            .zip(&mut before)
            .filter_map(|(c, before)| {
                let now = c.1.load(Relaxed);
                let new = now - std::mem::replace(before, now);
                (new != 0).then(|| format!("{} {:.0}", c.0, new as f64 / 10.0))
            })
            .collect();
        log!("per second: {}", line.join(", "));
    }
}
