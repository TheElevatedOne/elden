//! What the test rig can do in the game's world.
use std::{
    ffi::CString,
    fmt::Write as _,
    sync::{
        Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use eldenring::{
    cs::{BlockId, CSCamera, CSFlipper, CSNowLoadingHelper, ChrInsExt, GameMan, SoloParamRepository, WorldAreaTime, WorldChrMan},
    param::BONFIRE_WARP_PARAM_ST,
};
use elden_common::{log, memory, module};
use fromsoftware_shared::FromStatic;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::{
            Diagnostics::Debug::ReadProcessMemory,
            LibraryLoader::{GetModuleHandleA, GetProcAddress},
            Memory::{MEM_COMMIT, MEM_PRIVATE, MEMORY_BASIC_INFORMATION, PAGE_READWRITE, VirtualQuery},
            Threading::{GetCurrentProcess, GetCurrentThreadId},
        },
        UI::WindowsAndMessaging::{GetWindowThreadProcessId, SendMessageW, WM_ACTIVATEAPP},
    },
    core::{PCSTR, s},
};

use crate::{
    bench, capture, gpu,
    io::{on_game, pause, say, slow},
    pad,
    ride,
};

type Answer = Result<String, String>;

/// The camera's four rows while it is held in place, or while it follows the tour.
static CAMERA: Mutex<Option<[[f32; 4]; 4]>> = Mutex::new(None);

/// Messages that are still to be sent.
static FOCUS: AtomicUsize = AtomicUsize::new(0);

pub fn send_focus() {
    let window = HWND(gpu::WINDOW.load(Relaxed) as *mut _);
    // SAFETY: a message without pointers for a live window of this thread.
    unsafe {
        if FOCUS.load(Relaxed) > 0 && GetWindowThreadProcessId(window, None) == GetCurrentThreadId() {
            let left = FOCUS.fetch_sub(1, Relaxed) - 1;
            SendMessageW(window, WM_ACTIVATEAPP, Some(WPARAM(1 - left % 2)), Some(LPARAM(0)));
        }
    }
}

/// How many tufts of grass the last frame drew, and the most that the game allows in one.
fn grass() -> (i32, i32) {
    let at = module::game().base + 0x3d7b4ac;
    // SAFETY: two numbers in the data of this version of the game.
    let (limit, left) = unsafe { ((at as *const i32).read(), ((at + 4) as *const i32).read()) };
    (limit - left, limit)
}

/// What the game's store of grass did since a ride first asked: clusters that wanted room in it, those that got none
/// (which ends the handing out for that frame), and those that were thrown out for others.
static ASKED: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);
static THROWN: AtomicU64 = AtomicU64::new(0);
static STORE: AtomicUsize = AtomicUsize::new(0);
static GIVE: AtomicUsize = AtomicUsize::new(0);
static THROW: AtomicUsize = AtomicUsize::new(0);
type Four = unsafe extern "system" fn(usize, usize, usize, usize) -> usize;

unsafe extern "system" fn on_give(store: usize, entry: usize, c: usize, d: usize) -> usize {
    // SAFETY: the entry's fourth number is its cluster in the store, as the function itself reads it first; then the
    // original with what came in registers (it takes three arguments).
    unsafe {
        let new = ((entry + 0x18) as *const usize).read() == 0;
        let got = std::mem::transmute::<usize, Four>(GIVE.load(Relaxed))(store, entry, c, d);
        STORE.store(store, Relaxed);
        if new {
            ASKED.fetch_add(1, Relaxed);
            if got & 0xff == 0 {
                REFUSED.fetch_add(1, Relaxed);
            }
        }
        got
    }
}

unsafe extern "system" fn on_throw(a: usize, b: usize, c: usize, d: usize) -> usize {
    THROWN.fetch_add(1, Relaxed);
    // SAFETY: the original with what came in registers (it takes two arguments).
    unsafe { std::mem::transmute::<usize, Four>(THROW.load(Relaxed))(a, b, c, d) }
}

/// Counts from now on. On the game's thread, between two of its frames.
fn watch_grass() -> Result<(), String> {
    if GIVE.load(Relaxed) != 0 {
        return Ok(());
    }
    on_game(|| {
        let base = module::game().base;
        // SAFETY: two functions of this version of the game, with enough arguments for both.
        unsafe {
            elden_common::hook::function_into(base + 0xb95930, on_give as *const () as usize, &GIVE)
                .and_then(|_| elden_common::hook::function_into(base + 0xb95800, on_throw as *const () as usize, &THROW))
        }
    })?
}

/// Clusters that wait to be loaded, bytes of the store in use, and the three counts.
fn grass_store() -> [u64; 5] {
    let manager = match STORE.load(Relaxed) {
        0 => 0,
        store => memory::read::<usize>(store).unwrap_or(0),
    };
    let read = |at: usize| if manager == 0 { 0 } else { memory::read::<u64>(manager + at).unwrap_or(0) };
    [read(0x540), read(0x10), ASKED.load(Relaxed), REFUSED.load(Relaxed), THROWN.load(Relaxed)]
}

pub fn command(id: &str, line: &str) -> Answer {
    let words: Vec<&str> = line.split_whitespace().collect();
    let rest = &words[1..];
    let number = |i: usize, or: f64| rest.get(i).and_then(|w| w.parse().ok()).unwrap_or(or);
    match words[0] {
        "state" => on_game(state),
        "lazy" => Ok(crate::lazy::counts()),
        "garbage" => Ok(crate::garbage::counts()),
        "crumbs" => Ok(crate::crumbs::counts()),
        "plug" => crate::plug::command(number(0, 0.0) as u32, number(1, 0.0) as u32),
        "pool" => crate::pool::command(),
        "fills" => crate::fills::command(rest.first() == Some(&"change")),
        "lose" => crate::gpu::lose(),
        "stand" => crate::stand::command(number(0, 40.0) as u32),
        "constants" => Ok(crate::capture::watch::report()),
        "slow" => Ok(crate::slow::order(number(0, 0.0) as u32)),
        "inflight" => crate::capture::inflight::order(rest.first().and_then(|w| w.parse().ok())),
        "whodraws" => {
            crate::crumbs::WANTED[0].store(number(0, 0.0) as u32, std::sync::atomic::Ordering::Relaxed);
            crate::crumbs::WANTED[1].store(number(1, 6.0) as u32, std::sync::atomic::Ordering::Relaxed);
            Ok("see the log".into())
        }
        "load" => load(id, number(0, 150.0)),
        "pad" => {
            let pad = pad::parse(rest).ok_or("pad BUTTONS lx ly rx ry lt rt [seconds]")?;
            pad::hold(pad, rest.get(7).and_then(|s| s.parse().ok()).map(Duration::from_secs_f64));
            Ok(String::new())
        }
        "tap" => {
            press(rest)?;
            Ok(String::new())
        }
        "wait" => {
            std::thread::sleep(Duration::from_secs_f64(number(0, 1.0)));
            Ok(String::new())
        }
        "graces" => on_game(graces)?,
        "singletons" => {
            let base = module::game().base;
            let mut list: Vec<_> = from_singleton::map().iter().map(|(n, p)| (p.as_ptr() as usize - base, n)).collect();
            list.sort();
            let text: String = list.iter().map(|(rva, name)| format!("{rva:x} {name}\n")).collect();
            std::fs::write(crate::io::folder().join("singletons.txt"), text).map_err(|e| e.to_string())?;
            Ok(format!("{} singletons", list.len()))
        }
        "warp" => warp(id, rest),
        "goto" => {
            let p = [number(0, 0.0), number(1, 0.0), number(2, 0.0)].map(|v| v as f32);
            on_game(move || set_position(p))?
        }
        "time" => {
            let (h, m) = (number(0, 12.0) as u32, number(1, 0.0) as u32);
            let speed = rest.get(2).and_then(|w| w.parse::<f32>().ok());
            on_game(move || set_time(h, m, speed))?
        }
        // `effect ID`: a row of SpEffectParam for the player.
        "effect" => {
            let effect = number(0, 0.0) as i32;
            on_game(move || {
                // SAFETY: on the game's main thread.
                let world = unsafe { WorldChrMan::instance_mut() }.map_err(|e| e.to_string())?;
                world.main_player.as_mut().ok_or("no player")?.chr_ins.apply_speffect(effect, true);
                Ok(String::new())
            })?
        }
        "animation" => {
            let words: Vec<String> = rest.iter().map(|w| w.to_string()).collect();
            on_game(move || crate::animation::command(&words))?
        }
        // How many blades and bushes of grass the last frame drew, and the game's limit.
        // The count is whole just before the next frame starts it anew: the most of many looks.
        "grass" => {
            let (mut used, mut limit) = (0, 0);
            for _ in 0..400 {
                let (now, of) = grass();
                (used, limit) = (used.max(now), of);
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(format!("{used} of {limit}"))
        }
        // `grasspool [BYTES]`: the manager of the grass, what its store may hold and holds, and a new size for it.
        "grasspool" => {
            // The store tells where its manager is, as soon as a frame has asked it for grass. There can be more than one
            // object of the manager's kind in memory, so a search for them is only the second way.
            watch_grass()?;
            let asked = Instant::now();
            while STORE.load(Relaxed) == 0 && asked.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(20));
            }
            let manager = match STORE.load(Relaxed) {
                0 => {
                    let base = module::game().base;
                    let managers: Vec<usize> = objects(base + 0x2b7f508)
                        .into_iter()
                        .filter(|&m| memory::read::<usize>(m + 0x18) == Some(m))
                        .filter(|&m| memory::read::<u64>(m + 0x620).is_some_and(|room| (1 << 20..=1 << 30).contains(&room)))
                        .collect();
                    let [manager] = managers[..] else { return Err(format!("{} managers of the grass", managers.len())) };
                    manager
                }
                store => memory::read::<usize>(store).ok_or("the store of the grass can't be read")?,
            };
            if let Some(bytes) = rest.first().and_then(|b| b.parse::<u64>().ok()).filter(|&b| b > 0) {
                // SAFETY: a whole number of the manager that was just found, which the game only reads.
                unsafe { ((manager + 0x620) as *mut u64).write_volatile(bytes) };
            }
            if let Some(loads) = rest.get(1).and_then(|b| b.parse::<u32>().ok()) {
                // SAFETY: as above: how many clusters each of four workers may load in a frame, for both of its states.
                unsafe {
                    ((manager + 0x6a8) as *mut u32).write_volatile(loads);
                    ((manager + 0x6ac) as *mut u32).write_volatile(loads);
                }
            }
            let heap = memory::read::<usize>(manager + 8).unwrap_or(0);
            Ok(format!(
                "manager {manager:x}, level {}, loads {:?} state {}, {} of {} bytes, heap {heap:x} {}\n{}{}{}",
                memory::read::<u32>(manager + 0x24).unwrap_or(0),
                memory::read::<[u32; 2]>(manager + 0x6a8).unwrap_or_default(),
                memory::read::<u32>(manager + 0x6a4).unwrap_or(0),
                memory::read::<u64>(manager + 0x10).unwrap_or(0),
                memory::read::<u64>(manager + 0x620).unwrap_or(0),
                elden_common::rtti::class_of(heap).unwrap_or_else(|| "?".into()),
                dump(manager, 6),
                dump(manager + 0x5e8, 12),
                dump(heap, 24)
            ))
        }
        "distances" => on_game(crate::distances::command)?,
        "quality" => {
            let words: Vec<String> = rest.iter().map(|w| w.to_string()).collect();
            on_game(move || crate::quality::command(&words))?
        }
        // `focus TIMES`: tells the window that the player went to another program and came back, as with Alt-Tab. In the middle
        // of `Present`, where Windows may do that too.
        "focus" => {
            let times = number(0, 100.0) as usize * 2;
            FOCUS.store(times, Relaxed);
            let mut left = times;
            while left > 0 {
                std::thread::sleep(Duration::from_secs(1));
                let now = FOCUS.load(Relaxed);
                if now == left {
                    FOCUS.store(0, Relaxed);
                    return Err(format!("no answer after {} messages: the game hangs", times - now));
                }
                left = now;
            }
            Ok(String::new())
        }
        "speed" => {
            let speed = number(0, 1.0) as f32;
            on_game(move || {
                // SAFETY: on the game's main thread.
                let flipper = unsafe { CSFlipper::instance_mut() }.map_err(|e| e.to_string())?;
                flipper.game_speed = speed;
                Ok(String::new())
            })?
        }
        "camera" => camera(rest),
        "capture" => capture::start(rest.first().copied().unwrap_or("frame"), &rest.get(1..).unwrap_or_default().join(" ")),
        "weather" => {
            let kind = number(0, 0.0) as u16;
            on_game(move || set_weather(kind))?
        }
        "ride" => {
            let [name, speed, points @ ..] = rest else { return Err("ride NAME SPEED TILEX,TILEZ,X,Z ...".into()) };
            if let Err(e) = watch_grass() {
                log!("the store of the grass isn't counted: {e}");
            }
            let before = grass_store();
            ride::start(speed.parse().map_err(|_| "speed?")?, points)?;
            bench::start();
            let (mut said, mut tufts) = (0.0, String::from("at,used,limit,waiting,bytes,asked,refused,thrown\n"));
            let (mut most, mut limit, mut full, mut samples) = (0, 0, 0, 0);
            let (mut waiting, mut waited) = (0, 0);
            while let Some(d) = ride::distance() {
                if d - said > 200.0 {
                    said = d;
                    say(id, &format!("{d:.0} m"));
                }
                // The game draws no cluster of grass that doesn't fit into what is left of its number for a frame. The count
                // is whole just before the next frame starts it anew, so the most of many looks is the one of a frame.
                let (mut used, mut of) = (0, 0);
                for _ in 0..100 {
                    let (now, limit) = grass();
                    (used, of) = (used.max(now), limit);
                    std::thread::sleep(Duration::from_millis(1));
                }
                let store = grass_store();
                let _ = writeln!(
                    tufts,
                    "{d:.1},{used},{of},{},{},{},{},{}",
                    store[0],
                    store[1],
                    store[2] - before[2],
                    store[3] - before[3],
                    store[4] - before[4]
                );
                (waiting, waited) = (waiting.max(store[0]), waited + store[0]);
                (most, limit, samples) = (most.max(used), of, samples + 1);
                full += i32::from(of > 0 && of - used < of / 50);
            }
            let frames = bench::finish();
            aim_camera_free();
            bench::save(name, &frames);
            let _ = std::fs::write(crate::io::folder().join(format!("grass-{name}.csv")), tufts);
            let after = grass_store();
            Ok(format!(
                "{name}: {}; grass at most {most} of {limit}, full in {full} of {samples} looks; store: {} waiting at most, {:.1} \
                 on average, {} new, {} refused, {} thrown out",
                bench::summary(&frames),
                waiting,
                waited as f64 / f64::from(samples.max(1)),
                after[2] - before[2],
                after[3] - before[3],
                after[4] - before[4]
            ))
        }
        // `near BACK UP YAW [PITCH]` and `spin TURNS SECONDS [BACK] [UP] [TILT]`, see spin.rs.
        "near" => {
            if rest.is_empty() {
                crate::spin::stop();
            } else {
                let turn = crate::spin::Turn::Still { yaw: (number(2, 0.0) as f32).to_radians(), pitch: (number(3, 0.0) as f32).to_radians() };
                crate::spin::start(turn, number(0, 1.2) as f32, number(1, 1.6) as f32);
            }
            Ok(String::new())
        }
        "spin" => {
            if let Err(e) = watch_grass() {
                log!("the store of the grass isn't counted: {e}");
            }
            let before = grass_store();
            let turn = crate::spin::Turn::Around { turns: number(0, 1.0) as f32, tilt: number(4, 0.0) as f32 };
            crate::spin::start(turn, number(2, 4.0) as f32, number(3, 1.8) as f32);
            crate::gpu::behind();
            bench::start();
            let (begin, time) = (Instant::now(), Duration::from_secs_f64(number(1, 10.0)));
            let (mut most, mut limit, mut waiting, mut bytes) = (0, 0, 0, 0);
            while begin.elapsed() < time {
                let (now, of) = grass();
                (most, limit) = (most.max(now), of);
                let store = grass_store();
                (waiting, bytes) = (waiting.max(store[0]), bytes.max(store[1]));
                std::thread::sleep(Duration::from_millis(1));
            }
            let frames = bench::finish();
            let turned = crate::spin::stop();
            let after = grass_store();
            Ok(format!(
                "{turned} frames: {}; unfinished {}; grass at most {most} of {limit}; store: {waiting} waiting and {} MB at most, {} new, {} refused, {} thrown out",
                bench::summary(&frames),
                crate::gpu::behind(),
                bytes >> 20,
                after[2] - before[2],
                after[3] - before[3],
                after[4] - before[4]
            ))
        }
        "bench" => {
            let name = rest.first().copied().unwrap_or("bench");
            crate::gpu::behind();
            // Everything after the time is pressed meanwhile, as with `tap`.
            let buttons: Vec<String> = rest.iter().skip(2).map(|b| b.to_string()).collect();
            let presses = std::thread::spawn(move || press(&buttons));
            let frames = bench::record(Duration::from_secs_f64(number(1, 20.0)));
            presses.join().map_err(|_| "the buttons failed")??;
            bench::save(name, &frames);
            Ok(format!("{name}: {}; unfinished {}", bench::summary(&frames), crate::gpu::behind()))
        }
        "early" => {
            if rest.first() == Some(&"classes") {
                crate::early::classes();
            }
            Ok(crate::early::report())
        }
        "tasks" => crate::tasks::command(rest),
        "materials" => crate::materials::command(rest),
        "lights" => Ok(crate::lights::report()),
        "watch" => crate::watch::command(rest),
        "skip" => {
            crate::shadowmask::SKIP.store(number(0, 0.0) as u32, std::sync::atomic::Ordering::Relaxed);
            Ok(format!("{} left out so far", crate::shadowmask::skipped()))
        }
        "merge" => {
            if !rest.is_empty() {
                crate::merge::ON.store(number(0, 0.0) as u32, std::sync::atomic::Ordering::Relaxed);
            }
            Ok(crate::merge::report())
        }
        "join" => {
            if !rest.is_empty() {
                crate::join::ON.store(number(0, 0.0) as u32, std::sync::atomic::Ordering::Relaxed);
                crate::join::flush();
            }
            Ok(crate::join::report())
        }
        "without" => crate::merge::without(rest),
        "mask" => {
            crate::shadowmask::PERCENT.store(number(0, 0.0) as u32, std::sync::atomic::Ordering::Relaxed);
            Ok(String::new())
        }
        "ab" => ab(id, rest),
        "set" => {
            let [dll, name, value @ ..] = rest else { return Err("set DLL Section.Key value".into()) };
            set(dll, name, &value.join(" "))
        }
        "read" => {
            let what = rest.first().copied().unwrap_or_default();
            let count = number(1, 16.0) as usize;
            Ok(dump(address(what).ok_or("no such address")?, count))
        }
        // Numbers with a point or an f are single precision, others whole.
        "poke" => {
            let [what, values @ ..] = rest else { return Err("poke ADDRESS VALUE...".into()) };
            let at = address(what).ok_or("no such address")?;
            for (i, value) in values.iter().enumerate() {
                let bits = match value.contains('.') {
                    true => value.parse::<f32>().map_err(|_| "not a number")?.to_bits(),
                    false => value.parse::<u32>().map_err(|_| "not a number")?,
                };
                // SAFETY: for tests only; whoever writes the command knows the place.
                unsafe { ((at + i * 4) as *mut u32).write_volatile(bits) };
            }
            Ok(dump(at, values.len().div_ceil(2)))
        }
        "class" => {
            let at = address(rest.first().copied().unwrap_or_default()).ok_or("no such address")?;
            Ok(elden_common::rtti::class_of(at).unwrap_or_else(|| "none".into()))
        }
        "quit" => std::process::exit(0),
        other => Err(format!("unknown command {other}")),
    }
}

/// Buttons one after the other, and numbers for seconds in between.
fn press<T: AsRef<str>>(what: &[T]) -> Result<(), String> {
    for name in what.iter().map(AsRef::as_ref) {
        match name.parse::<f64>() {
            Ok(seconds) => pause(seconds),
            Err(_) => tap(name).ok_or_else(|| format!("no button {name}"))?,
        }
    }
    Ok(())
}

fn tap(name: &str) -> Option<()> {
    let pad = pad::parse(&[name])?;
    if slow() {
        pad::hold(pad, None);
        pause(0.2);
        pad::hold(pad::parse(&["-"])?, None);
        pause(0.2);
        return Some(());
    }
    pad::hold(pad, Some(Duration::from_millis(120)));
    std::thread::sleep(Duration::from_millis(350));
    Some(())
}

/// An address as text: `exe+1234`, `exe+1234>10>8` (follow pointers), or a plain hexadecimal number.
fn address(text: &str) -> Option<usize> {
    let mut parts = text.split('>');
    let first = parts.next()?;
    let hex = |s: &str| usize::from_str_radix(s.trim_start_matches("0x"), 16).ok();
    let mut at = match first.strip_prefix("exe+") {
        Some(rva) => module::game().base + hex(rva)?,
        None => hex(first)?,
    };
    for offset in parts {
        at = memory::read::<usize>(at)? + hex(offset)?;
    }
    Some(at)
}

/// The objects of the game that start with this table of functions, looked for in all memory that it can write to.
fn objects(table: usize) -> Vec<usize> {
    let (mut found, mut at, mut buffer) = (Vec::new(), 0x10000usize, vec![0u8; 1 << 20]);
    while at < 0x7fff_0000_0000 {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: asks about an address, with room for the answer.
        if unsafe { VirtualQuery(Some(at as *const _), &mut info, size_of_val(&info)) } == 0 {
            break;
        }
        let (start, size) = (info.BaseAddress as usize, info.RegionSize);
        if info.State == MEM_COMMIT && info.Protect == PAGE_READWRITE && info.Type == MEM_PRIVATE {
            for offset in (0..size).step_by(buffer.len()) {
                let n = (size - offset).min(buffer.len());
                // SAFETY: the call checks the source, and the target has room for `n` bytes.
                let read = unsafe {
                    ReadProcessMemory(GetCurrentProcess(), (start + offset) as *const _, buffer.as_mut_ptr().cast(), n, None)
                };
                if read.is_ok() {
                    let words = buffer[..n].chunks_exact(8).enumerate();
                    found.extend(words.filter(|(_, w)| usize::from_le_bytes((*w).try_into().unwrap()) == table).map(|(i, _)| start + offset + i * 8));
                }
            }
        }
        at = start + size.max(0x1000);
    }
    found
}

fn dump(at: usize, count: usize) -> String {
    let mut out = String::new();
    for i in (0..count).step_by(2) {
        let _ = write!(out, "{:x}:", at + i * 8);
        for k in i..(i + 2).min(count) {
            match memory::read::<u64>(at + k * 8) {
                Some(v) => {
                    let (a, b) = (f32::from_bits(v as u32), f32::from_bits((v >> 32) as u32));
                    let _ = write!(out, "  {v:016x} ({a:.4} {b:.4})");
                }
                None => out.push_str("  --"),
            }
        }
        out.push('\n');
    }
    out
}

struct Player {
    block: String,
    position: [f32; 3],
    local: [f32; 4],
}

/// Only on the game's main thread.
fn player() -> Option<Player> {
    // SAFETY: on the game's main thread, and nothing is kept.
    let world = unsafe { WorldChrMan::instance() }.ok()?;
    let player = world.main_player.as_ref()?;
    let p = &player.chr_ins.modules.physics.position;
    let local = &player.block_position;
    Some(Player {
        block: player.current_block_id.to_string(),
        position: [p.0, p.1, p.2],
        local: [local.x, local.y, local.z, local.yaw],
    })
}

fn loading() -> Option<[bool; 4]> {
    // Four flags in front of the last two numbers.
    let helper = CSNowLoadingHelper::instance_ptr().ok()? as usize;
    memory::read::<[u8; 4]>(helper + 0xEC).map(|f| f.map(|b| b != 0))
}

fn state() -> String {
    let mut out = String::new();
    match player() {
        Some(p) => {
            let _ = writeln!(out, "player {} world {:.1?} local {:.2?}", p.block, p.position, p.local);
        }
        None => out.push_str("no player\n"),
    }
    let _ = writeln!(out, "loading flags {:?}", loading());
    // SAFETY: on the game's main thread.
    unsafe {
        if let Ok(t) = WorldAreaTime::instance() {
            let _ = writeln!(out, "clock {:02}:{:02} speed {}", t.clock.hours(), t.clock.minutes(), t.time_passage_multiplier);
        }
        if let Ok(f) = CSFlipper::instance() {
            let _ = writeln!(out, "fps {:.1} mode {} fixed {} interval {}", f.calculated_fps, (&raw const f.flip_mode_current).cast::<u32>().read(), f.fixed_fps, f.vsync_interval);
        }
        if let Ok(c) = CSCamera::instance() {
            let m = &c.pers_cam_1;
            let _ = writeln!(out, "camera fov {:.3} near {} far {} mask {:x}", m.fov, m.near_plane, m.far_plane, c.camera_mask);
        }
    }
    out
}

fn in_world() -> Result<bool, String> {
    on_game(|| player().is_some())
}

/// Presses A until the last save is loaded and the character can move.
fn load(id: &str, limit: f64) -> Answer {
    let start = Instant::now();
    while !in_world()? {
        if start.elapsed().as_secs_f64() > limit {
            return Err("the save didn't load".into());
        }
        tap("A");
        std::thread::sleep(Duration::from_millis(650));
    }
    say(id, &format!("player after {:.0} s", start.elapsed().as_secs_f64()));
    settle(id, limit)
}

/// Waits until the loading screen is gone and the character stands still.
fn settle(id: &str, limit: f64) -> Answer {
    let start = Instant::now();
    let mut last = None;
    let mut still = 0;
    let mut told = 0;
    while still < if slow() { 3 } else { 8 } {
        if start.elapsed().as_secs_f64() > limit {
            return Err("loading didn't end".into());
        }
        std::thread::sleep(Duration::from_millis(250));
        let now = on_game(|| player().map(|p| p.position))?;
        let busy = on_game(|| loading().is_some_and(|f| !f[1]))?;
        // Standing still is never exact: the numbers shake a little.
        let same = now.zip(last).is_some_and(|(a, b): ([f32; 3], [f32; 3])| a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 0.02));
        still = if (same || slow()) && !busy { still + 1 } else { 0 };
        last = now;
        if start.elapsed().as_secs() > told {
            told = start.elapsed().as_secs() + 1;
            say(id, &format!("{:.1} s: at {now:?}, loading {:?}", start.elapsed().as_secs_f64(), on_game(loading)?));
        }
    }
    say(id, &format!("settled after {:.0} s", start.elapsed().as_secs_f64()));
    on_game(state)
}

fn graces() -> Answer {
    let mut out = String::new();
    each_grace(|id, g| {
        let _ = writeln!(
            out,
            "{id} m{:02}_{:02}_{:02} entity {} pos {:.1} {:.1} {:.1} text {}",
            g.area_no(), g.grid_x_no(), g.grid_z_no(), g.bonfire_entity_id(), g.pos_x(), g.pos_y(), g.pos_z(), g.text_id1()
        );
    })?;
    Ok(out)
}

fn each_grace(mut visit: impl FnMut(u32, &BONFIRE_WARP_PARAM_ST)) -> Result<(), String> {
    // SAFETY: on the game's main thread.
    let params = unsafe { SoloParamRepository::instance() }.map_err(|e| e.to_string())?;
    for (id, row) in params.rows::<eldenring::cs::BonfireWarpParam>() {
        visit(id, row);
    }
    Ok(())
}

/// `warp GRACE` (its row in BonfireWarpParam), or `warp AREA X Z ENTITY` with the entity of a place to start from.
fn warp(id: &str, words: &[&str]) -> Answer {
    let numbers: Vec<i64> = words.iter().filter_map(|w| w.parse().ok()).collect();
    let (area, x, z, entity) = match numbers[..] {
        [row] => on_game(move || {
            let mut found = None;
            each_grace(|id, g| {
                if i64::from(id) == row {
                    // The place to stand in front of a grace has its number minus 970.
                    found = Some((g.area_no(), g.grid_x_no(), g.grid_z_no(), g.bonfire_entity_id() - 970));
                }
            })?;
            found.ok_or_else(|| format!("no grace {row}"))
        })??,
        [area, x, z, entity] => (area as u8, x as u8, z as u8, entity as u32),
        _ => return Err("warp GRACE | warp AREA X Z ENTITY".into()),
    };
    on_game(move || {
        // SAFETY: on the game's main thread.
        let game = unsafe { GameMan::instance_mut() }.map_err(|e| e.to_string())?;
        game.move_map_target = BlockId::from_parts(area, x, z, 0);
        game.initial_area_entity_id = entity;
        game.disable_map_enter_anim = true;
        game.warp_requested = true;
        Ok::<(), String>(())
    })??;
    crate::gpu::behind();
    std::thread::sleep(Duration::from_secs(2));
    // With how many handed over frames weren't finished on the card, that often, while the game was loading.
    settle(id, if slow() { 1200.0 } else { 120.0 }).map(|text| format!("{text}; unfinished {}", crate::gpu::behind()))
}

fn set_position(p: [f32; 3]) -> Answer {
    // SAFETY: on the game's main thread.
    let world = unsafe { WorldChrMan::instance_mut() }.map_err(|e| e.to_string())?;
    let player = world.main_player.as_mut().ok_or("no player")?;
    let physics = &mut player.chr_ins.modules.physics;
    physics.position.0 = p[0];
    physics.position.1 = p[1];
    physics.position.2 = p[2];
    physics.chr_proxy_pos_update_requested = true;
    Ok(String::new())
}

fn set_time(hour: u32, minute: u32, speed: Option<f32>) -> Answer {
    // SAFETY: on the game's main thread.
    let time = unsafe { WorldAreaTime::instance_mut() }.map_err(|e| e.to_string())?;
    time.request_time(hour, minute, 0);
    if let Some(speed) = speed {
        time.time_passage_multiplier = speed;
    }
    Ok(String::new())
}

/// What the event scripts' ChangeWeather does: a request of kind, time and "at once". 0 default, 1 rain, 2 snow, 4 fog,
/// 5 cloudless, 7 puffy clouds.
fn set_weather(kind: u16) -> Answer {
    let weather = *from_singleton::map().get("WorldAreaWeather").ok_or("no weather")?;
    // SAFETY: the singleton's pointer, on the game's main thread; the offsets are the ones of that function.
    unsafe {
        let at = weather.cast::<usize>().read();
        if at == 0 {
            return Err("no weather yet".into());
        }
        ((at + 0x88) as *mut u16).write(kind);
        ((at + 0x8c) as *mut f32).write(1.0e6);
        ((at + 0x90) as *mut u8).write(1);
        ((at + 0x91) as *mut u8).write(1);
    }
    Ok(String::new())
}

pub fn aim_camera(m: [[f32; 4]; 4]) {
    *CAMERA.lock().unwrap_or_else(|e| e.into_inner()) = Some(m);
}

fn aim_camera_free() {
    *CAMERA.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// `camera free`, `camera hold` (where it is), `camera X Y Z YAW PITCH` (degrees, world position).
fn camera(words: &[&str]) -> Answer {
    let set = |m| *CAMERA.lock().unwrap_or_else(|e| e.into_inner()) = m;
    match words {
        ["free"] => set(None),
        ["hold"] => {
            let now = on_game(|| {
                // SAFETY: on the game's main thread.
                let c = unsafe { CSCamera::instance() }.map_err(|e| e.to_string())?;
                let m = &c.pers_cam_1.matrix;
                Ok::<_, String>([
                    [m.0.0, m.0.1, m.0.2, m.0.3],
                    [m.1.0, m.1.1, m.1.2, m.1.3],
                    [m.2.0, m.2.1, m.2.2, m.2.3],
                    [m.3.0, m.3.1, m.3.2, m.3.3],
                ])
            })??;
            set(Some(now));
            return Ok(format!("{now:.3?}"));
        }
        _ => {
            let n: Vec<f32> = words.iter().filter_map(|w| w.parse().ok()).collect();
            let [x, y, z, yaw, pitch] = n[..] else { return Err("camera free | hold | X Y Z YAW PITCH".into()) };
            set(Some(look(x, y, z, yaw.to_radians(), pitch.to_radians())));
        }
    }
    Ok(String::new())
}

pub fn look(x: f32, y: f32, z: f32, yaw: f32, pitch: f32) -> [[f32; 4]; 4] {
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    let forward = [sy * cp, sp, cy * cp];
    let right = [cy, 0.0, -sy];
    let up = [
        forward[1] * right[2] - forward[2] * right[1],
        forward[2] * right[0] - forward[0] * right[2],
        forward[0] * right[1] - forward[1] * right[0],
    ];
    [[right[0], right[1], right[2], 0.0], [up[0], up[1], up[2], 0.0], [forward[0], forward[1], forward[2], 0.0], [x, y, z, 1.0]]
}

/// Runs after the game moved its camera and before it is used for drawing.
pub fn hold_camera(_: f32) {
    let Some(m) = crate::spin::rows().or_else(|| *CAMERA.lock().unwrap_or_else(|e| e.into_inner())) else { return };
    // SAFETY: on the game's main thread.
    if let Ok(c) = unsafe { CSCamera::instance_mut() } {
        let to = &mut c.pers_cam_1.matrix;
        for (row, from) in [&mut to.0, &mut to.1, &mut to.2, &mut to.3].into_iter().zip(m) {
            (row.0, row.1, row.2, row.3) = (from[0], from[1], from[2], from[3]);
        }
    }
}

/// Changes a setting of one of our mods for this session.
fn set(dll: &str, name: &str, value: &str) -> Answer {
    let text = |s: &str| CString::new(s).map_err(|e| e.to_string());
    let (file, name_c, value_c) = (text(&format!("{dll}.dll"))?, text(name)?, text(value)?);
    // SAFETY: the export has this signature (common/src/config.rs), and the strings outlive the call.
    unsafe {
        let module = GetModuleHandleA(PCSTR(file.as_ptr().cast())).map_err(|_| format!("{dll} isn't loaded"))?;
        let f = GetProcAddress(module, s!("elden_set")).ok_or("it has no elden_set")?;
        let f: unsafe extern "C" fn(*const i8, *const i8) -> i32 = std::mem::transmute(f);
        if f(name_c.as_ptr(), value_c.as_ptr()) == 0 {
            return Err(format!("{name} = {value} isn't possible"));
        }
    }
    Ok(String::new())
}

/// `ab DLL Section.Key A B SECONDS ROUNDS`: A and B in turns, so that both meet the same conditions.
fn ab(id: &str, words: &[&str]) -> Answer {
    let [dll, name, a, b, seconds, rounds] = words else { return Err("ab DLL Section.Key A B SECONDS ROUNDS".into()) };
    let time = Duration::from_secs_f64(seconds.parse().map_err(|_| "seconds?")?);
    let rounds: usize = rounds.parse().map_err(|_| "rounds?")?;
    let mut all = [Vec::new(), Vec::new()];
    for round in 0..rounds {
        for which in if round % 2 == 0 { [0, 1] } else { [1, 0] } {
            set(dll, name, [a, b][which])?;
            std::thread::sleep(Duration::from_millis(1000));
            all[which].extend(bench::record(time));
        }
    }
    for (value, frames) in [a, b].iter().zip(&all) {
        bench::save(&format!("{name}-{value}"), frames);
        say(id, &format!("{name} = {value}: {}", bench::summary(frames)));
    }
    log!("ab done");
    Ok(String::new())
}
