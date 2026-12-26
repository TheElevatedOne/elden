//! Writes every buffer, texture and heap that comes and goes into `names.txt`, with the time of day. Together with a list of the
//! addresses that the driver gave them, it says what was at the address of a page fault. With `ELDEN_NAMES=1` and `ELDEN_EARLY=1`.
use std::{
    fs::File,
    io::{BufWriter, Write},
    sync::{Mutex, OnceLock, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

static OUT: OnceLock<Option<Mutex<BufWriter<File>>>> = OnceLock::new();

pub fn line(text: impl FnOnce() -> String) {
    let out = OUT.get_or_init(|| {
        std::env::var_os("ELDEN_NAMES")?;
        let file = File::create(crate::io::folder().join("names.txt")).ok()?;
        // What the card's last moments were must not stay in memory.
        std::thread::spawn(|| {
            loop {
                std::thread::sleep(Duration::from_millis(100));
                if let Some(Some(out)) = OUT.get() {
                    _ = out.lock().unwrap_or_else(PoisonError::into_inner).flush();
                }
            }
        });
        Some(Mutex::new(BufWriter::with_capacity(1 << 20, file)))
    });
    let Some(out) = out else { return };
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64();
    let text = text();
    _ = writeln!(out.lock().unwrap_or_else(PoisonError::into_inner), "{now:.6} {text}");
}
