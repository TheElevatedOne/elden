//! The engine's task system in a frame. It goes through 168 groups one after the other. Up to six threads ("runners", 0 is the
//! main thread) take part in a group, and the next one begins when all that have to are through with their part. This writes
//! down when each thread saw a group and when it was through. The addresses are those of game version 1.17.2.
use std::{
    fmt::Write as _,
    fs,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize, Ordering::Relaxed},
    },
    time::Duration,
};

use elden_common::{hook, module, time::ticks};

/// `(scheduler, out: the group, runner)`: which group it is now; moves on if all are through.
const NOW: usize = 0x26d8c10;
/// `(scheduler, group, runner)`: this runner is through.
const DONE: usize = 0x26d8b60;
/// `(time, task, queue, runner)`: runs one task.
const RUN: usize = 0x26d94b0;

static NOW_WAS: AtomicUsize = AtomicUsize::new(0);
static DONE_WAS: AtomicUsize = AtomicUsize::new(0);
static RUN_WAS: AtomicUsize = AtomicUsize::new(0);
static ON: AtomicBool = AtomicBool::new(false);
static SCHEDULER: AtomicUsize = AtomicUsize::new(0);
static SEEN: [AtomicI32; 8] = [const { AtomicI32::new(-2) }; 8];
static THROUGH: [AtomicI32; 8] = [const { AtomicI32::new(-2) }; 8];
static SPINS: [AtomicU32; 8] = [const { AtomicU32::new(0) }; 8];

#[derive(Clone, Copy)]
struct Event {
    at: i64,
    group: i32,
    runner: u8,
    /// b'g' sees the group, b'd' through with it, b'r' and b'e' begin and end of a task
    kind: u8,
    /// Times it asked in vain before; for tasks the function table of the task.
    more: u32,
}

/// Room for the events and how many there are; a lock here would show in what is measured.
const ROOM: usize = 4_000_000;
static EVENTS: AtomicUsize = AtomicUsize::new(0);
static COUNT: AtomicUsize = AtomicUsize::new(0);

fn note(event: Event) {
    let i = COUNT.fetch_add(1, Relaxed);
    if i < ROOM {
        // SAFETY: inside of the room, and nobody else has this place.
        unsafe { (EVENTS.load(Relaxed) as *mut Event).add(i).write(event) };
    }
}

unsafe extern "system" fn now(scheduler: usize, out: *mut i32, runner: i32, d: usize) -> usize {
    // SAFETY: the game's own arguments for the function that was hooked.
    let result = unsafe {
        let was: unsafe extern "system" fn(usize, *mut i32, i32, usize) -> usize = std::mem::transmute(NOW_WAS.load(Relaxed));
        was(scheduler, out, runner, d)
    };
    if ON.load(Relaxed) {
        SCHEDULER.store(scheduler, Relaxed);
        let r = runner as usize & 7;
        // SAFETY: the original just wrote it.
        let group = unsafe { *out };
        if SEEN[r].swap(group, Relaxed) != group {
            note(Event { at: ticks(), group, runner: r as u8, kind: b'g', more: SPINS[r].swap(0, Relaxed) });
        } else {
            SPINS[r].fetch_add(1, Relaxed);
        }
    }
    result
}

unsafe extern "system" fn done(scheduler: usize, group: *const i32, runner: i32, d: usize) {
    if ON.load(Relaxed) {
        let r = runner as usize & 7;
        // SAFETY: the game's own argument.
        let g = unsafe { *group };
        if THROUGH[r].swap(g, Relaxed) != g {
            note(Event { at: ticks(), group: g, runner: r as u8, kind: b'd', more: 0 });
        }
    }
    // SAFETY: as above.
    unsafe {
        let was: unsafe extern "system" fn(usize, *const i32, i32, usize) = std::mem::transmute(DONE_WAS.load(Relaxed));
        was(scheduler, group, runner, d)
    }
}

unsafe extern "system" fn run(time: f32, task: *const usize, queue: u32, runner: i32) {
    // SAFETY: as above.
    let was: unsafe extern "system" fn(f32, *const usize, u32, i32) = unsafe { std::mem::transmute(RUN_WAS.load(Relaxed)) };
    if !ON.load(Relaxed) {
        // SAFETY: as above.
        return unsafe { was(time, task, queue, runner) };
    }
    // SAFETY: a task has two pointers, the task and what runs it instead of it; the first word of an object is its table.
    let table = unsafe {
        let what = if *task.add(1) == 0 { *task } else { *task.add(1) };
        *(what as *const usize)
    };
    let more = (table - module::game().base) as u32;
    let r = runner as usize & 7;
    let group = SEEN[r].load(Relaxed);
    note(Event { at: ticks(), group, runner: r as u8, kind: b'r', more });
    // SAFETY: as above.
    unsafe { was(time, task, queue, runner) };
    note(Event { at: ticks(), group, runner: r as u8, kind: b'e', more });
}

fn install() -> Result<(), String> {
    static ONCE: Mutex<bool> = Mutex::new(false);
    let mut once = ONCE.lock().unwrap_or_else(|e| e.into_inner());
    if *once {
        return Ok(());
    }
    let base = module::game().base;
    for (at, detour, was) in [
        (NOW, now as *const () as usize, &NOW_WAS),
        (DONE, done as *const () as usize, &DONE_WAS),
        (RUN, run as *const () as usize, &RUN_WAS),
    ] {
        // SAFETY: the functions have these arguments in this version of the game.
        unsafe { hook::function_into(base + at, detour, was)? };
    }
    *once = true;
    Ok(())
}

/// `tasks NAME SECONDS`: writes tasks-NAME.csv. `tasks begin`, then `tasks end NAME`: the same around other commands.
pub fn command(words: &[&str]) -> Result<String, String> {
    match words {
        ["begin"] => {
            begin()?;
            Ok("recording".into())
        }
        ["end", name] => end(name),
        [name, time] => {
            begin()?;
            std::thread::sleep(Duration::from_secs_f32(time.parse().map_err(|_| "not a number")?));
            end(name)
        }
        _ => Err("tasks NAME SECONDS | tasks begin | tasks end NAME".into()),
    }
}

fn begin() -> Result<(), String> {
    install()?;
    if EVENTS.load(Relaxed) == 0 {
        EVENTS.store(Vec::<Event>::with_capacity(ROOM).leak().as_mut_ptr() as usize, Relaxed);
    }
    COUNT.store(0, Relaxed);
    ON.store(true, Relaxed);
    Ok(())
}

fn end(name: &str) -> Result<String, String> {
    ON.store(false, Relaxed);
    std::thread::sleep(Duration::from_millis(50));
    // SAFETY: written up to there, and nobody writes any more.
    let events = unsafe { std::slice::from_raw_parts(EVENTS.load(Relaxed) as *const Event, COUNT.load(Relaxed).min(ROOM)) };
    // What every runner has to do in every group: queue and mode.
    let scheduler = SCHEDULER.load(Relaxed);
    let mut text = String::new();
    if scheduler != 0 {
        // SAFETY: the scheduler lives as long as the game.
        unsafe {
            let (groups, table) = (*((scheduler + 8) as *const i32), *((scheduler + 0x10) as *const *const [[u32; 2]; 6]));
            let _ = writeln!(text, "events {}", *((scheduler + 0xb8) as *const u8));
            for g in 0..groups.clamp(0, 400) {
                let row = *table.add(g as usize);
                let _ = writeln!(text, "group,{g},{}", row.map(|[queue, mode]| format!("{queue:x}:{mode}")).join(","));
            }
        }
    }
    for e in events {
        let _ = writeln!(text, "{},{},{},{},{:x}", e.kind as char, e.at, e.group, e.runner, e.more);
    }
    fs::write(crate::io::folder().join(format!("tasks-{name}.csv")), text).map_err(|e| e.to_string())?;
    Ok(format!("{} events", events.len()))
}
