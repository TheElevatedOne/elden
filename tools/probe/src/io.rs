//! Commands from the host. It writes "<id> <command>" to `cmd` in the folder named by ELDEN_PROBE; every line of the
//! answer goes to `out` as "<id> <text>", the last one is "<id> done".
use std::{
    fs,
    io::Write,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::{Mutex, OnceLock, mpsc},
    time::Duration,
};

use elden_common::log;

type Work = Box<dyn FnOnce() + Send>;
static WAITING: Mutex<Vec<Work>> = Mutex::new(Vec::new());

pub fn folder() -> &'static PathBuf {
    static FOLDER: OnceLock<PathBuf> = OnceLock::new();
    FOLDER.get_or_init(|| std::env::var("ELDEN_PROBE").map(PathBuf::from).unwrap_or_else(|_| ".".into()))
}

/// Runs in every frame on the game's main thread.
pub fn run_waiting(_: f32) {
    let work = std::mem::take(&mut *WAITING.lock().unwrap_or_else(|e| e.into_inner()));
    for w in work {
        w();
    }
}

/// The processor draws (`run.sh --cpu`), so a frame can take seconds.
pub fn slow() -> bool {
    static SLOW: OnceLock<bool> = OnceLock::new();
    *SLOW.get_or_init(|| std::env::var_os("ELDEN_SLOW").is_some())
}

/// Sleeps, or lets as many frames go by as the game would take for that time at its longest step.
pub fn pause(seconds: f64) {
    if !slow() {
        return std::thread::sleep(Duration::from_secs_f64(seconds));
    }
    for _ in 0..(seconds * 10.0).ceil() as u32 {
        let _ = on_game(|| ());
    }
}

/// Runs something on the game's main thread and waits for the result.
pub fn on_game<R: Send + 'static>(work: impl FnOnce() -> R + Send + 'static) -> Result<R, String> {
    let (tell, hear) = mpsc::channel();
    let work: Work = Box::new(move || {
        if let Ok(r) = catch_unwind(AssertUnwindSafe(work)) {
            let _ = tell.send(r);
        }
    });
    WAITING.lock().unwrap_or_else(|e| e.into_inner()).push(work);
    hear.recv_timeout(Duration::from_secs(if slow() { 900 } else { 20 })).map_err(|e| format!("the game didn't do it: {e}"))
}

pub fn say(id: &str, text: &str) {
    let path = folder().join("out");
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let lines: String = text.lines().map(|l| format!("{id} {l}\n")).collect();
        let _ = file.write_all(lines.as_bytes());
    }
}

pub fn serve() {
    let path = folder().join("cmd");
    log!("waiting for commands in {}", path.display());
    loop {
        std::thread::sleep(Duration::from_millis(20));
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let _ = fs::remove_file(&path);
        for line in text.lines() {
            let Some((id, command)) = line.trim().split_once(' ') else { continue };
            log!("> {command}");
            let result = catch_unwind(AssertUnwindSafe(|| crate::world::command(id, command)));
            let answer = match result {
                Ok(Ok(text)) => text,
                Ok(Err(e)) => format!("error: {e}"),
                Err(_) => "error: panic, see probe.log".into(),
            };
            if !answer.is_empty() {
                say(id, &answer);
            }
            say(id, "done");
        }
    }
}
